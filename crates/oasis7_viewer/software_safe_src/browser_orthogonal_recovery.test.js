import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { continueBrowserOutbox } from "./browser_orthogonal_recovery.js";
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
const ok = value => ({ ok: true, json: async () => value });

beforeEach(() => {
  controller = new AbortController();
  calls = [];
  stages = ["authority", "resume", "intent"];
  account = () => ok({ api_version: 2, ok: true, authentication: { state: "authenticated" }, account: { account_id: "player" } });
  guard = () => ok({ ok: true, enabled: false, authenticated: false, reason: "deployment_unavailable" });
  vi.stubGlobal("isSecureContext", true);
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

it.each(["switch", "unknown", "cancel", "migration"])("preserves read access but stops before replay on %s", async reason => {
  guard = () => {
    if (reason === "switch") account = () => ok({ api_version: 2, ok: true, authentication: { state: "authenticated" }, account: { account_id: "other" } });
    if (reason === "cancel") controller.abort();
    if (reason === "unknown") throw new Error("unavailable");
    if (reason === "migration") return ok({ ok: true, enabled: true, authenticated: true, legacy_execution_policy: "session_execution" });
    return ok({ ok: true, enabled: false, authenticated: false, reason: "deployment_unavailable" });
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
