import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { continueBrowserOutbox, inspectBrowserResources, submitFirstBrowserOperation } from "./browser_orthogonal_recovery.js";
import { createBrowserControlOperation } from "./orthogonal_browser_control.js";
import { openBrowserDelegatedSession } from "./orthogonal_browser_session.js";

vi.mock("./viewer_runtime_config_module.js", () => ({
  viewerRuntimeConfig: () => ({ orthogonalContinue: { world: { world_id: "world", genesis_digest: "genesis" }, servicePublicKey: "service" } }),
}));
vi.mock("./browser_game_identity.js", () => ({
  createBrowserGameDatabase: () => ({ close: vi.fn() }),
  createBrowserOwnerIdentity: () => ({ getExisting: async () => ({ publicKeyHex: "ab".repeat(32) }) }),
}));
vi.mock("./orthogonal_browser_session.js", () => ({ openBrowserDelegatedSession: vi.fn() }));

let account, guard, stages, calls, controller, close;
const start = () => continueBrowserOutbox(controller.signal);
const ok = value => ({ ok: true, status: 200, json: async () => value });

beforeEach(() => {
  controller = new AbortController();
  calls = [];
  stages = ["authority", "resume", "intent"];
  account = () => ok({ api_version: 2, ok: true, authentication: { state: "authenticated" }, account: { account_id: "player" } });
  guard = () => ok({ ok: true, enabled: false, authenticated: false, executor_available: false, reason: "deployment_unavailable", presets: [] });
  vi.stubGlobal("isSecureContext", true);
  vi.stubGlobal("navigator", { locks: { request: vi.fn(async (name, options, run) => run({ name })) } });
  vi.stubGlobal("fetch", vi.fn(async (url, options) => {
    const path = new URL(url, location.origin).pathname;
    calls.push(path.split("/").at(-1));
    if (path === "/api/public/hosted-account/v2/session") return account();
    if (path === "/v1/agent-client/capabilities") return guard();
    return new Response(new Uint8Array([1]));
  }));
  close = vi.fn();
  openBrowserDelegatedSession.mockImplementation(async ({ endpoint }) => ({
    close,
    continueExisting: async beforeSend => {
      const control = createBrowserControlOperation(endpoint, 5000, { beforeSend });
      for (const stage of stages) await control.call(stage, new Uint8Array([1, 2]), new Uint8Array([3]));
      return { retained: 0, oldEpochRequiresProof: [] };
    },
  }));
});
afterEach(() => { vi.unstubAllGlobals(); vi.resetAllMocks(); });

it("excludes hosted execution only before each replay and rechecks account after that lookup", async () => {
  stages.push("intent", "resume");
  await expect(start()).resolves.toBe("reconciled");
  expect(calls).toEqual([
    "session", "session", "authority", "session", "resume",
    "session", "capabilities", "session", "intents",
    "session", "capabilities", "session", "intents",
    "session", "resume", "session",
  ]);
  const posts = fetch.mock.calls.filter(([, settings]) => settings.method === "POST");
  expect(posts).toHaveLength(2);
  for (const [url, settings] of posts) {
    expect(url).toBe(location.origin + "/v1/intents");
    expect(settings).toMatchObject({ credentials: "omit", redirect: "error", body: new Uint8Array([1, 2]) });
  }
  expect(close).toHaveBeenCalledOnce();
});

it.each(["switch", "unknown", "cancel", "migration", "management_only"])("preserves read access but stops before replay on %s", async reason => {
  guard = () => {
    if (reason === "switch") account = () => ok({ api_version: 2, ok: true, authentication: { state: "authenticated" }, account: { account_id: "other" } });
    if (reason === "cancel") controller.abort();
    if (reason === "unknown") throw new Error("unavailable");
    if (reason === "management_only") return ok({ ok: true, enabled: true, authenticated: true, legacy_execution_policy: "management_only" });
    if (reason === "migration") return ok({ ok: true, enabled: true, authenticated: true, legacy_execution_policy: "session_execution" });
    return ok({ ok: true, enabled: false, authenticated: false, executor_available: false, reason: "deployment_unavailable", presets: [] });
  };
  await expect(start()).rejects.toThrow();
  expect(calls).toContain("authority");
  expect(calls).toContain("resume");
  expect(calls).toContain("capabilities");
  expect(calls).not.toContain("intents");
  expect(close).toHaveBeenCalled();
});

it("refuses to post a registration or revocation through Continue", async () => {
  for (const kind of ["delegate", "revoke"]) {
    stages = [kind];
    await expect(start()).rejects.toThrow("unexpected Continue operation");
    expect(calls).not.toContain(kind);
  }
});

it("does not open any session without authenticated v2 evidence", async () => {
  account = () => ({ ok: false, status: 401 });
  await expect(start()).rejects.toMatchObject({ code: "sign_in_required" });
  expect(openBrowserDelegatedSession).not.toHaveBeenCalled();
});

const firstBinding = () => ({
  config: { world: { world_id: "world", genesis_digest: "genesis" }, servicePublicKey: "service" },
  agentId: "canonical-agent", ownerKey: "ab".repeat(32), accountId: "player",
  verify: vi.fn(async () => "signed-player"),
});
function installFirstSession() {
  const send = async (kind, beforeSend) => {
    const control = createBrowserControlOperation(location.origin, 5000, { beforeSend });
    await control.call("authority", new Uint8Array([1]));
    await control.call(kind, new Uint8Array([2]));
    return { retained: 0, oldEpochRequiresProof: [] };
  };
  const registerFirst = vi.fn(check => send("delegate", check));
  const executeFirst = vi.fn((action, check) => send("intent", check));
  openBrowserDelegatedSession.mockResolvedValue({ close, registerFirst, executeFirst });
  return { registerFirst, executeFirst };
}

it("uses the pinned owner partition for explicit registration and only the signed player's first build", async () => {
  const { registerFirst, executeFirst } = installFirstSession();
  const binding = firstBinding();
  await expect(submitFirstBrowserOperation(controller.signal, binding, "delegate")).resolves.toBe("registered");
  expect(registerFirst).toHaveBeenCalledOnce();
  expect(executeFirst).not.toHaveBeenCalled();
  expect(calls).toContain("delegate");
  await expect(submitFirstBrowserOperation(controller.signal, binding, "intent")).resolves.toBe("reconciled");
  expect(registerFirst).toHaveBeenCalledOnce();
  expect(executeFirst).toHaveBeenCalledWith({
    action_id: "build_factory_smelter_mk1", player_id: "signed-player", target_agent_id: "canonical-agent",
    actor_agent_id: null, auth: null, public_key: null,
  }, expect.any(Function));
  expect(openBrowserDelegatedSession.mock.calls.map(args => args[2].createNew)).toEqual([true, false]);
  const keys = navigator.locks.request.mock.calls.map(([name]) => name);
  expect(keys[0]).toBe(keys[2]);
  expect(keys[1]).toBe('oasis7:browser-agent:["world","genesis","player","canonical-agent"]');
  expect(calls.filter(stage => stage === "capabilities")).toHaveLength(2);
  expect(calls).toContain("intents");
});

it.each(["world", "account", "owner", "busy", "other_agent", "legacy", "switch", "missing_locks"])(
  "blocks new writes when the original binding or lock is invalid (%s)", async fault => {
    installFirstSession();
    const binding = firstBinding();
    if (fault === "world") binding.config.world.genesis_digest = "other";
    if (fault === "account") binding.accountId = "other";
    if (fault === "owner") binding.ownerKey = "ef".repeat(32);
    if (fault === "busy") navigator.locks.request.mockImplementationOnce((name, options, run) => run(null));
    if (fault === "missing_locks") vi.stubGlobal("navigator", {});
    if (fault === "other_agent") binding.verify.mockResolvedValueOnce("signed-player").mockResolvedValue("replacement");
    if (fault === "legacy") guard = () => ok({ ok: true, enabled: true, authenticated: true, legacy_execution_policy: "session_execution" });
    if (fault === "switch") guard = () => {
      account = () => ({ status: 401 });
      return ok({ ok: true, enabled: false, authenticated: false, executor_available: false, reason: "deployment_unavailable", presets: [] });
    };
    await expect(submitFirstBrowserOperation(controller.signal, binding, "delegate")).rejects.toThrow();
    expect(calls).not.toContain("delegate");
    expect(calls).not.toContain("intents");
  });

it("allows only signed reads without a cross-tab lock", async () => {
  vi.stubGlobal("navigator", {});
  await expect(start()).rejects.toMatchObject({ code: "locks_unavailable" });
  expect(calls).toContain("resume");
  expect(calls).not.toContain("intents");
});

it("reads only the approved Agent in the pinned partition and revalidates the owner before display", async () => {
  const binding = firstBinding();
  const snapshot = { view: { electricity: "-3" }, continuation: { retained: 1 } };
  const inspectResources = vi.fn(async (agent, check) => {
    expect(agent).toBe(binding.agentId);
    const control = createBrowserControlOperation(location.origin, 5000, { beforeSend: check });
    await control.call("authority", new Uint8Array([1]));
    await control.call("view", new Uint8Array([2]), new Uint8Array([3]));
    return snapshot;
  });
  openBrowserDelegatedSession.mockResolvedValue({ close, inspectResources });
  await expect(inspectBrowserResources(controller.signal, binding)).resolves.toBe(snapshot);
  expect(openBrowserDelegatedSession.mock.calls[0][2].createNew).toBe(false);
  expect(binding.verify).toHaveBeenCalledTimes(2);
  expect(calls.filter(stage => stage !== "session")).toEqual(["authority", "view"]);
  const [url, settings] = fetch.mock.calls.find(([url]) => url.endsWith("/v1/world/view"));
  expect(url).toBe(location.origin + "/v1/world/view");
  expect(settings).toMatchObject({ credentials: "omit", redirect: "error", method: "GET" });
  expect(close).toHaveBeenCalledOnce();
});

it.each(["intent", "delegate", "revoke", "resume", "world", "switch", "owner", "cancel"])(
  "fails closed on an unexpected resource operation or stale binding (%s)", async fault => {
    const binding = firstBinding();
    if (fault === "world") binding.config.world.world_id = "other-world";
    if (fault === "owner") binding.verify.mockResolvedValueOnce("signed-player").mockResolvedValue("other-player");
    const inspectResources = vi.fn(async (agent, check) => {
      await check("authority");
      await check(["owner", "switch", "cancel"].includes(fault) ? "view" : fault);
      if (fault === "switch") account = () => ({ status: 401 });
      if (fault === "cancel") controller.abort();
      return { view: { electricity: "-3" } };
    });
    openBrowserDelegatedSession.mockResolvedValue({ close, inspectResources });
    await expect(inspectBrowserResources(controller.signal, binding)).rejects.toThrow();
    if (fault === "world") expect(inspectResources).not.toHaveBeenCalled();
    expect(calls.filter(stage => stage !== "session")).toEqual([]);
  });
