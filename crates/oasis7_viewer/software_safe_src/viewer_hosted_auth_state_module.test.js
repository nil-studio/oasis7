import { beforeEach, describe, expect, it, vi } from "vitest";
import { installSession } from "./viewer_auth_session_module.js";
import { createViewerHostedAuthStateModule } from "./viewer_hosted_auth_state_module.js";
import { HOSTED_QA_SESSION_STORAGE_PREFIX } from "./software_safe_constants.js";

const endpoint = "ws://127.0.0.1:7777/ws";
const key = `${HOSTED_QA_SESSION_STORAGE_PREFIX}:${endpoint}`;
const qaPage = "http://127.0.0.1/viewer.html?hosted_test_login=1";
const qaSession = {
  playerId: "test-player",
  loginChannel: "test",
  deviceSessionId: "device",
  releaseToken: "release",
  registrationGrant: "grant",
  issuedAtUnixMs: 0,
  sessionEpoch: 0,
};

function createModule({ page = qaPage, mode = "hosted_public_join", overrides = {} } = {}) {
  return createViewerHostedAuthStateModule({
    deploymentMode: () => mode,
    initialWsUrl: () => endpoint,
    viewerAuthBootstrapObject: "__OASIS7_VIEWER_AUTH__",
    viewerAuthPrivateKey: "private_key",
    viewerAuthPublicKey: "public_key",
    viewerPlayerIdKey: "player_id",
    windowRef: { location: new URL(page), localStorage: window.localStorage, ...overrides },
  });
}

describe("viewer hosted auth state module", () => {
  beforeEach(() => window.localStorage.clear());

  it.each([
    "https://world.example.test/viewer.html",
    "https://world.example.test/viewer.html?hosted_test_login=1",
    "https://127.0.0.1.example.test/viewer.html?hosted_test_login=1",
    "http://127.0.0.1/viewer.html",
    "http://localhost/viewer.html?hosted_test_login=off",
  ])("keeps %s guest on startup and reset without touching local credentials", async page => {
    const localStorage = { getItem: vi.fn(), setItem: vi.fn(), removeItem: vi.fn() };
    const read = vi.fn();
    const bootstrap = new Proxy({}, { get: read });
    const module = createModule({ page, overrides: { localStorage, __OASIS7_VIEWER_AUTH__: bootstrap } });
    for (const auth of [module.resolveViewerAuthState(), module.resolveAuthBootstrap()]) {
      expect(auth).toMatchObject({ available: false, source: "guest_only", error: null });
    }
    module.persistHostedPlayerSession(await installSession({}, { ...qaSession, available: true, source: "hosted_test_login" }));
    module.clearHostedPlayerSession();
    for (const spy of [read, ...Object.values(localStorage)]) expect(spy).not.toHaveBeenCalled();
  });

  it("reserves explicitly embedded credentials for trusted local startup", () => {
    window.localStorage.setItem(key, JSON.stringify(qaSession));
    const overrides = { __OASIS7_VIEWER_AUTH__: { player_id: "local", public_key: "AB", private_key: "CD" } };
    const local = createModule({ mode: "trusted_local_only", overrides });
    expect(local.resolveViewerAuthState()).toMatchObject({
      available: true, playerId: "local", publicKey: "ab", privateKey: "cd", registrationStatus: "registered",
    });
    expect(createModule({ mode: "trusted_local_only" }).resolveViewerAuthState().available).toBe(false);
    expect(createModule({ mode: "unknown", overrides }).resolveViewerAuthState().available).toBe(false);
    expect(createModule({ overrides }).resolveViewerAuthState().playerId).toBe("test-player");
  });

  it.each(["127.0.0.1", "localhost", "[::1]"])("round-trips only the QA projection on %s", async host => {
    const module = createModule({ page: `http://${host}/viewer.html?hosted_test_login=1` });
    const auth = await installSession({}, {
      ...qaSession, available: true, source: "hosted_test_login", maskedLoginHint: "do not store",
    });
    module.persistHostedPlayerSession(auth);
    expect(JSON.parse(window.localStorage.getItem(key))).toEqual(qaSession);
    const restored = module.resolveViewerAuthState();
    expect(restored).toMatchObject({
      ...qaSession, available: true, source: "hosted_browser_storage", registrationStatus: "issued",
    });
    module.persistHostedPlayerSession(await installSession({}, { ...restored, sessionEpoch: 7 }));
    expect(module.resolveViewerAuthState().sessionEpoch).toBe(7);
    module.clearHostedPlayerSession();
    expect(module.resolveViewerAuthState().available).toBe(false);
  });

  it.each(["hosted_account_cookie", "hosted_runtime_issue", "guest_only"])("never persists %s", async source => {
    createModule().persistHostedPlayerSession(await installSession({}, { ...qaSession, available: true, source }));
    expect(window.localStorage.length).toBe(0);
  });

  it("ignores retired storage and rejects malformed or unrelated records in the QA slot", () => {
    const module = createModule();
    window.localStorage.setItem(`oasis7.hosted_player_session.v1:${endpoint}`, JSON.stringify(qaSession));
    expect(module.resolveViewerAuthState().available).toBe(false);
    for (const record of [
      { player_id: "player", device_session_id: "device", release_token: "token", login_channel: "test" },
      { ...qaSession, loginChannel: "email" },
      { ...qaSession, deviceSessionId: null },
      { ...qaSession, playerId: "  " },
      { ...qaSession, releaseToken: {} },
    ]) {
      window.localStorage.setItem(key, JSON.stringify(record));
      expect(module.resolveViewerAuthState().available).toBe(false);
      expect(window.localStorage.getItem(key)).toBeNull();
    }
  });

  it("drops malformed metadata without rewriting the stored session", () => {
    const raw = JSON.stringify({ ...qaSession, issuedAtUnixMs: "invalid", sessionEpoch: "invalid" });
    window.localStorage.setItem(key, raw);
    expect(createModule().resolveViewerAuthState()).toMatchObject({
      available: true, issuedAtUnixMs: null, sessionEpoch: null,
    });
    expect(window.localStorage.getItem(key)).toBe(raw);
  });
});
