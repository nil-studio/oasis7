import { webcrypto } from "node:crypto";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@solidjs/testing-library";
import {
  accountErrorNotice,
  createPasskeyAccountClient,
  mountPasskeyAccount,
} from "./viewer_passkey_account_module.js";
import { createBrowserLocalIdentity } from "./browser_local_identity.js";
import { generateEphemeralEd25519Keypair } from "./viewer_auth_crypto.js";
import { createHostedWorldAccount } from "./viewer_hosted_world_account_module.js";
import { createViewerLocalEntry } from "./viewer_local_entry.js";
import { LocalGameGate } from "./viewer_local_gate.jsx";

function jsonResponse(status, body) {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
  };
}

function makeMemoryDb() {
  const map = new Map();
  return {
    async get(key) {
      return map.has(key) ? structuredClone(map.get(key)) : undefined;
    },
    async update(key, updater) {
      const current = map.has(key) ? structuredClone(map.get(key)) : undefined;
      const next = updater(current);
      if (next === undefined) map.delete(key);
      else map.set(key, structuredClone(next));
      return structuredClone(next);
    },
    close() {},
  };
}

function baseCaps(overrides = {}) {
  return {
    api_version: 2,
    ok: true,
    csrf_token: "a".repeat(64),
    registration_enabled: true,
    passkey: { available: true },
    email: { available: false },
    email_recovery: { available: false },
    native_key: { available: false },
    custody_management: { available: false },
    ...overrides,
    local_identity: {
      available: true,
      first_bind_available: true,
      enrollment_recovery: true,
      enrollment_enabled: true,
      session_cookie_present: false,
      algorithm: "Ed25519",
      protocol_version: 1,
      namespace: "ns-11305",
      origins: [location.origin],
      options_path: "/api/public/hosted-account/v2/local-identity/options",
      complete_path: "/api/public/hosted-account/v2/local-identity/complete",
      ...(overrides.local_identity || {}),
    },
  };
}

function findEnabledButton(root, text) {
  const btn = [...root.querySelectorAll("button")].find(b => b.textContent === text);
  return btn && !btn.disabled ? btn : null;
}

describe("Issue #11305 Viewer follow-up convergence (B2, B5, A3, U1-U4)", () => {
  beforeEach(() => {
    vi.stubGlobal("crypto", webcrypto);
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("B2 + U1: createViewerLocalEntry clears stale session cookies with pinned CSRF, resets wiped-server local identity only on explicit action, and CAS-fences concurrent two-tab resetIdentity", async () => {
    const db = makeMemoryDb();
    let cookiePresent = true;
    let activeAccount = null;
    const logoutHeaders = [];
    const fetchWithOrigin = vi.fn(async (url, init = {}) => {
      if (url.endsWith("/capabilities")) {
        return jsonResponse(200, baseCaps({
          csrf_token: cookiePresent ? "1".repeat(64) : "2".repeat(64),
          local_identity: {
            session_cookie_present: cookiePresent,
            origins: ["https://localhost"],
          },
        }));
      }
      if (url.endsWith("/session")) {
        if (activeAccount) {
          return jsonResponse(200, {
            api_version: 2,
            ok: true,
            authentication: { state: "authenticated", method: "browser_local" },
            account: { account_id: activeAccount, display_name: "Player" },
          });
        }
        return jsonResponse(401, { api_version: 2, ok: false, error_code: "session_expired" });
      }
      if (url.endsWith("/logout")) {
        logoutHeaders.push(init.headers?.["X-Oasis7-CSRF"]);
        cookiePresent = false;
        return jsonResponse(200, { api_version: 2, ok: true });
      }
      if (url.endsWith("/local-identity/options")) {
        const body = JSON.parse(init.body);
        const op = (body.intent === "enroll" ? "E" : "R").repeat(43);
        return jsonResponse(200, {
          api_version: 2,
          ok: true,
          expires_at: Date.now() + 60_000,
          challenge: {
            intent: body.intent,
            origin: "https://localhost",
            namespace: "ns-11305",
            public_key: body.public_key,
            operation_id: op,
            nonce: "ab".repeat(32),
          },
        });
      }
      if (url.endsWith("/local-identity/complete")) {
        const body = JSON.parse(init.body);
        if (body.operation_id.startsWith("R")) {
          return jsonResponse(401, { api_version: 2, ok: false, error_code: "authentication_failed" });
        }
        activeAccount = "rebuilt-local-account";
        cookiePresent = true;
        return jsonResponse(200, {
          api_version: 2,
          ok: true,
          phase: "authenticated",
          account: { account_id: activeAccount, display_name: "Rebuilt" },
        });
      }
      throw new Error(`unexpected URL ${url}`);
    });

    const entry = createViewerLocalEntry({
      client: createPasskeyAccountClient({ fetch: fetchWithOrigin }),
      location: { origin: "https://localhost" },
      storage: db,
    });
    const tabBEntry = createViewerLocalEntry({
      client: createPasskeyAccountClient({ fetch: fetchWithOrigin }),
      location: { origin: "https://localhost" },
      storage: db,
    });

    expect(await entry.run("inspect")).toEqual({ phase: "session_expired" });
    expect(await entry.run("clear_stale_session")).toEqual({ phase: "new_player" });
    expect(logoutHeaders).toEqual(["1".repeat(64)]);

    expect(await entry.run("enroll")).toEqual({
      phase: "account_ready",
      accountId: "rebuilt-local-account",
    });
    activeAccount = null;
    cookiePresent = false;

    expect(await entry.run("inspect")).toEqual({ phase: "resume_available" });
    expect(await tabBEntry.run("inspect")).toEqual({ phase: "resume_available" });
    expect(await entry.run("resume")).toEqual({ phase: "authentication_failed" });

    expect(await entry.run("reset_local")).toEqual({ phase: "new_player" });
    // Tab B still holds the pre-reset observed public key and must fail closed instead of clobbering Tab A's replacement key.
    expect(await tabBEntry.run("reset_local")).toEqual({ phase: "local_identity_changed" });

    // Direct concurrent store.resetIdentity(expectedPublicKeyHex) race: only one winner commits.
    const storeA = createBrowserLocalIdentity({ namespace: "ns-11305", location: { origin: "https://localhost" }, storage: db });
    const storeB = createBrowserLocalIdentity({ namespace: "ns-11305", location: { origin: "https://localhost" }, storage: db });
    const beforeRace = (await storeA.getExisting()).publicKeyHex;
    const outcomes = await Promise.allSettled([
      storeA.resetIdentity(beforeRace),
      storeB.resetIdentity(beforeRace),
    ]);
    const fulfilled = outcomes.filter(item => item.status === "fulfilled");
    const rejected = outcomes.filter(item => item.status === "rejected");
    expect(fulfilled).toHaveLength(1);
    expect(rejected).toHaveLength(1);
    expect(rejected[0].reason?.code).toBe("local_identity_changed");
    expect((await storeA.getExisting()).publicKeyHex).toBe(fulfilled[0].value.publicKeyHex);

    expect(await entry.run("enroll")).toEqual({
      phase: "account_ready",
      accountId: "rebuilt-local-account",
    });
  });

  it("B2 + U1: LocalGameGate renders direct stale-session cleanup and existingOnly PasskeyAccountSurface unlocks registration after 401 authentication_failed", async () => {
    let cookiePresent = true;
    const logoutHeaders = [];
    vi.stubGlobal("fetch", vi.fn(async (url, init = {}) => {
      if (url.endsWith("/capabilities")) {
        return jsonResponse(200, baseCaps({
          csrf_token: "c".repeat(64),
          local_identity: {
            session_cookie_present: cookiePresent,
            origins: [location.origin],
          },
        }));
      }
      if (url.endsWith("/session")) {
        return jsonResponse(401, { api_version: 2, ok: false, error_code: "session_expired" });
      }
      if (url.endsWith("/logout")) {
        logoutHeaders.push(init.headers?.["X-Oasis7-CSRF"]);
        cookiePresent = false;
        return jsonResponse(200, { api_version: 2, ok: true });
      }
      throw new Error(`unexpected ${url}`);
    }));

    const view = render(() => <LocalGameGate locale="zh" requestAdmission={vi.fn()} />);
    const clearBtn = await screen.findByRole("button", { name: "清理失效会话" });
    expect(screen.getByRole("button", { name: "重新核对" })).toBeVisible();
    clearBtn.click();
    await waitFor(() => expect(logoutHeaders).toEqual(["c".repeat(64)]));
    view.unmount();

    // B2 retired-key path: existingOnly surface starts with registration hidden, then unlocks after 401 authentication_failed on login.
    const root = document.createElement("div");
    document.body.append(root);
    let loginAttempted = false;
    const authFailFetch = vi.fn(async (url) => {
      if (url.endsWith("/capabilities")) return jsonResponse(200, baseCaps());
      if (url.endsWith("/session")) return jsonResponse(401, { api_version: 2, ok: false, error_code: "session_expired" });
      if (url.endsWith("/passkeys/authentication/options")) {
        const id = "A".repeat(43);
        return jsonResponse(200, {
          api_version: 2,
          ok: true,
          ceremony_id: id,
          operation_id: id,
          options: { publicKey: { challenge: "AAAA" } },
        });
      }
      if (url.endsWith("/passkeys/authentication/complete")) {
        loginAttempted = true;
        return jsonResponse(401, { api_version: 2, ok: false, error_code: "authentication_failed" });
      }
      if (url.includes("/operations/")) return jsonResponse(200, { api_version: 2, ok: true, phase: "pending" });
      if (url.endsWith("/cancel")) return jsonResponse(200, { api_version: 2, ok: true, phase: "cancelled" });
      throw new Error(`unexpected ${url}`);
    });
    const fakeCredentials = {
      get: vi.fn(async () => ({
        id: "cred-1",
        rawId: new Uint8Array([1, 2, 3, 4]),
        type: "public-key",
        response: {
          clientDataJSON: new Uint8Array([5, 6]),
          authenticatorData: new Uint8Array([7, 8]),
          signature: new Uint8Array([9, 10]),
          userHandle: new Uint8Array([11, 12]),
        },
      })),
    };
    const surface = mountPasskeyAccount(root, {
      client: createPasskeyAccountClient({ fetch: authFailFetch, credentials: fakeCredentials }),
      existingOnly: true,
      gateLocale: "zh",
    });
    await waitFor(() => expect(findEnabledButton(root, "使用通行密钥登录")).toBeTruthy());
    expect(root.textContent).not.toContain("免邮箱创建账号");

    findEnabledButton(root, "使用通行密钥登录").click();
    await waitFor(() => expect(loginAttempted).toBe(true));
    await waitFor(() => expect(findEnabledButton(root, "免邮箱创建账号")).toBeTruthy());
    surface.dispose();
    root.remove();
  });

  it("B5: createHostedWorldAccount cleans local state on release failures, stops 10s renewal on 401 session_expired, and ignores delayed renewal failures from a superseded session", async () => {
    vi.useFakeTimers();
    const state = { auth: { available: false, source: "guest_only" } };
    const recovery = {
      load: vi.fn(async () => null),
      save: vi.fn(async () => true),
      clear: vi.fn(async () => {}),
    };
    let refreshReject = null;
    let deferredRefreshResolve = null;
    let releaseReject = null;
    const fetchMock = vi.fn(async (url) => {
      if (url.endsWith("/capabilities")) return jsonResponse(200, baseCaps());
      if (url.endsWith("/world/join")) {
        return jsonResponse(200, {
          api_version: 2,
          ok: true,
          world: { state: "registration_pending" },
          grant: {
            player_id: "hosted-player-1",
            device_session_id: "dev-1",
            world_session_epoch: 1,
            registration_grant: "grant-1",
          },
        });
      }
      if (url.endsWith("/world/refresh")) {
        if (deferredRefreshResolve) {
          return await new Promise(resolve => { deferredRefreshResolve = resolve; });
        }
        if (refreshReject) return jsonResponse(refreshReject.status, refreshReject.body);
        return jsonResponse(200, {
          api_version: 2,
          ok: true,
          world: { state: "bound" },
          grant: {
            player_id: "hosted-player-1",
            device_session_id: "dev-1",
            world_session_epoch: 1,
            registration_grant: "grant-2",
          },
        });
      }
      if (url.endsWith("/world/release")) {
        if (releaseReject) return jsonResponse(releaseReject.status, releaseReject.body);
        return jsonResponse(200, { api_version: 2, ok: true, world: { state: "released" } });
      }
      throw new Error(`unexpected ${url}`);
    });
    vi.stubGlobal("fetch", fetchMock);

    const worldAccount = createHostedWorldAccount({
      state,
      recovery,
      generateKeypair: () => generateEphemeralEd25519Keypair(),
      register: vi.fn(async () => {}),
      render: vi.fn(),
      clearLegacy: vi.fn(),
    });

    await worldAccount.join({ account_id: "acc-1" });
    expect(state.auth.available).toBe(true);

    // Delayed renewal from acc-1 must never invalidate a newly joined acc-2 session.
    deferredRefreshResolve = () => {};
    await vi.advanceTimersByTimeAsync(10_000);
    const resolveStaleRefresh = deferredRefreshResolve;
    deferredRefreshResolve = null;

    worldAccount.invalidate();
    await worldAccount.join({ account_id: "acc-2" });
    expect(state.auth).toMatchObject({ available: true, hostedAccountId: "acc-2" });

    resolveStaleRefresh(jsonResponse(401, { api_version: 2, ok: false, error_code: "session_expired" }));
    await Promise.resolve();
    await Promise.resolve();
    expect(state.auth).toMatchObject({ available: true, hostedAccountId: "acc-2", error: null });

    releaseReject = { status: 401, body: { api_version: 2, ok: false, error_code: "session_expired" } };
    await expect(worldAccount.release()).resolves.toBeUndefined();
    expect(state.auth).toMatchObject({ available: false, source: "guest_only" });

    releaseReject = null;
    await worldAccount.join({ account_id: "acc-1" });
    expect(state.auth.available).toBe(true);
    refreshReject = { status: 401, body: { api_version: 2, ok: false, error_code: "session_expired" } };

    await vi.advanceTimersByTimeAsync(10_000);
    expect(state.auth).toMatchObject({ available: false, source: "guest_only" });
    const callsAfterInvalidate = fetchMock.mock.calls.length;
    await vi.advanceTimersByTimeAsync(30_000);
    expect(fetchMock.mock.calls.length).toBe(callsAfterInvalidate);
  });

  it("A3 + U2 + U3 + U4: releases 403 csrf_failed pending ceremonies, gives pending operation feedback + cancel button, clears stale notice on late recheck, and labels all endpoints in zh/en", async () => {
    expect(accountErrorNotice({ code: "csrf_failed", status: 403, endpoint: "/world/join" }))
      .toContain("申请进入世界：");
    expect(accountErrorNotice({ code: "csrf_failed", status: 403, endpoint: "/world/join" }, undefined, "en"))
      .toContain("Request world entry:");
    expect(accountErrorNotice({ code: "session_expired", status: 401, endpoint: "/local-identity/options" }))
      .toContain("创建本机身份挑战：上次登录已失效");
    expect(accountErrorNotice({ code: "invalid_request", status: 400, endpoint: "/recovery/eligibility?secret=1" }))
      .toContain("邮箱账号恢复：");
    expect(accountErrorNotice({ code: "invalid_request", status: 400, endpoint: "/recovery/eligibility?secret=1" }))
      .not.toContain("secret=1");
    expect(accountErrorNotice({ code: "reauth_required", status: 403, endpoint: "/actions" }))
      .toContain("创建安全操作授权：");

    const root = document.createElement("div");
    document.body.append(root);
    let mode = "csrf_fail_complete";
    let sessionCall = 0;
    const opId = "P".repeat(43);
    const fetchMock = vi.fn(async (url) => {
      if (url.endsWith("/capabilities")) {
        return jsonResponse(200, baseCaps({
          local_identity: { session_cookie_present: mode === "late_recheck" },
        }));
      }
      if (url.endsWith("/session")) {
        sessionCall += 1;
        if (mode === "late_recheck" && sessionCall >= 2) {
          return jsonResponse(200, {
            api_version: 2,
            ok: true,
            authentication: { state: "authenticated", method: "webauthn" },
            account: { account_id: "tab-b-acc", display_name: "Tab B Pilot" },
          });
        }
        return jsonResponse(401, { api_version: 2, ok: false, error_code: "session_expired" });
      }
      if (url.endsWith("/passkeys/authentication/options")) {
        return jsonResponse(200, {
          api_version: 2,
          ok: true,
          ceremony_id: opId,
          operation_id: opId,
          options: { publicKey: { challenge: "AAAA" } },
        });
      }
      if (url.endsWith("/passkeys/authentication/complete")) {
        if (mode === "csrf_fail_complete") {
          return jsonResponse(403, { api_version: 2, ok: false, error_code: "csrf_failed" });
        }
        return jsonResponse(202, {
          api_version: 2,
          ok: false,
          error_code: "operation_pending",
          operation_id: opId,
          next_action: "check_original_operation",
        });
      }
      if (url.includes(`/operations/${opId}`)) {
        return jsonResponse(200, { api_version: 2, ok: true, phase: "pending" });
      }
      if (url.includes(`/ceremonies/${opId}/cancel`)) {
        return jsonResponse(200, { api_version: 2, ok: true, phase: "cancelled" });
      }
      throw new Error(`unexpected ${url}`);
    });
    const fakeCredentials = {
      get: vi.fn(async () => ({
        id: "cred-u2",
        rawId: new Uint8Array([1, 2, 3, 4]),
        type: "public-key",
        response: {
          clientDataJSON: new Uint8Array([5, 6]),
          authenticatorData: new Uint8Array([7, 8]),
          signature: new Uint8Array([9, 10]),
          userHandle: null,
        },
      })),
    };
    const surface = mountPasskeyAccount(root, {
      client: createPasskeyAccountClient({ fetch: fetchMock, credentials: fakeCredentials }),
      onJoinWorld: vi.fn(),
      gateLocale: "zh",
    });
    await waitFor(() => expect(findEnabledButton(root, "使用通行密钥登录")).toBeTruthy());

    findEnabledButton(root, "使用通行密钥登录").click();
    await waitFor(() => expect(root.textContent).toContain("安全校验已失效"));
    expect(root.textContent).not.toContain("待核对操作：");

    mode = "pending_complete";
    findEnabledButton(root, "使用通行密钥登录").click();
    await waitFor(() => expect(root.textContent).toContain(`待核对操作：${opId}`));

    findEnabledButton(root, "核对原操作进度").click();
    await waitFor(() => expect(root.textContent).toContain("原操作仍在等待确认"));

    findEnabledButton(root, "取消待定操作并重试").click();
    await waitFor(() => expect(root.textContent).not.toContain("待核对操作："));

    mode = "late_recheck";
    sessionCall = 0;
    await surface.refresh(false);
    expect(root.textContent).toContain("Tab B Pilot");
    expect(root.textContent).not.toContain("登录会话已过期");

    surface.dispose();
    root.remove();
  });
});
