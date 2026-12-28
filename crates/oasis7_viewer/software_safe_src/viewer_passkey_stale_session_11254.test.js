import { describe, expect, it, vi } from "vitest";
import { accountErrorNotice, createPasskeyAccountClient, mountPasskeyAccount } from "./viewer_passkey_account_module.js";
const buttonByText = (root, label) => [...root.querySelectorAll("button")].find((node) => node.textContent === label);
const mockCreatedPasskey = (rawByte = 7) => ({
  id: "AQ", type: "public-key", rawId: new Uint8Array([rawByte]),
  response: { clientDataJSON: new Uint8Array([2]), attestationObject: new Uint8Array([3]) },
});
const mockAssertedPasskey = (rawByte = 7) => ({
  id: "AQ", type: "public-key", rawId: new Uint8Array([rawByte]),
  response: { clientDataJSON: new Uint8Array([2]), authenticatorData: new Uint8Array([3]), signature: new Uint8Array([4]), userHandle: new Uint8Array([5]) },
});
const jsonReply = (status, body) => ({ ok: status >= 200 && status < 300, status, json: async () => body });
const capsReply = (csrf_token, session_cookie_present) => jsonReply(200, { api_version: 2, ok: true, csrf_token, registration_enabled: true, passkey: { available: true }, local_identity: { available: true, session_cookie_present } });
const expiredSessionReply = () => jsonReply(401, { api_version: 2, ok: false, error_code: "session_expired" });
const authedSessionReply = (account) => jsonReply(200, { api_version: 2, ok: true, account, authentication: { state: "authenticated", method: "webauthn" } });

describe("Issue #11254 stale session recovery and cross-tab session protection", () => {

  it("keeps ordinary anonymous first-time visitors clean without stale-session prompt or cleanup button", async () => {
    const root = document.createElement("section");
    const fetch = vi.fn(async (url) => {
      if (url.endsWith("/capabilities")) {
        return capsReply("anon-pre-csrf", false);
      }
      if (url.endsWith("/session")) return expiredSessionReply();
      throw new Error(`unexpected ${url}`);
    });
    const surface = mountPasskeyAccount(root, { client: createPasskeyAccountClient({ fetch }) });
    await vi.waitFor(() => expect(buttonByText(root, "免邮箱创建账号")?.disabled).toBe(false));
    expect(root.textContent).not.toContain("上次登录已失效");
    expect(buttonByText(root, "清理失效会话")).toBeUndefined();
    expect(root.textContent).toContain("使用通行密钥，通过指纹、面容或设备解锁创建账号");
    surface.dispose();
  });

  it("shows explicit stale-session recovery when residual cookie exists, clears via pinned CSRF without touching local keys, and enables registration", async () => {
    const root = document.createElement("section");
    const localKeyStore = { publicKeyHex: "aa".repeat(32), wipeCalled: false };
    let hasSidCookie = true;
    let signedInAccount = null;
    const postCalls = [];
    const fetch = vi.fn(async (url, init = {}) => {
      if (init.method === "POST") postCalls.push({ url, csrf: init.headers["X-Oasis7-CSRF"] });
      if (url.endsWith("/capabilities")) {
        return capsReply(hasSidCookie ? "stale-sid-csrf" : "fresh-pre-csrf", hasSidCookie);
      }
      if (url.endsWith("/session")) {
        return signedInAccount
          ? authedSessionReply(signedInAccount)
          : expiredSessionReply();
      }
      if (url.endsWith("/logout")) {
        expect(init.headers["X-Oasis7-CSRF"]).toBe("stale-sid-csrf");
        hasSidCookie = false;
        return jsonReply(200, { api_version: 2, ok: true });
      }
      if (url.endsWith("/passkeys/registration/options")) {
        if (hasSidCookie) {
          return jsonReply(401, { api_version: 2, ok: false, error_code: "session_expired", diagnostic_id: "diag-reg-stale-1" });
        }
        expect(init.headers["X-Oasis7-CSRF"]).toBe("fresh-pre-csrf");
        return jsonReply(200, { api_version: 2, ok: true, ceremony_id: "C".repeat(43), operation_id: "C".repeat(43), options: { publicKey: { challenge: "AQ", user: { id: "Ag" } } } });
      }
      if (url.endsWith("/passkeys/registration/complete")) {
        hasSidCookie = true;
        signedInAccount = { account_id: "account-new-1", display_name: "新玩家 001" };
        return jsonReply(200, { api_version: 2, ok: true, phase: "account_registered", account: signedInAccount });
      }
      if (url.includes("/credentials") || url.includes("/sessions")) return jsonReply(200, { credentials: [], sessions: [], next_cursor: null });
      throw new Error(`unexpected ${url}`);
    });
    const create = vi.fn(async () => mockCreatedPasskey(11));
    const onAuthenticated = vi.fn();
    const onAccountState = vi.fn();
    const client = createPasskeyAccountClient({ fetch, credentials: { create }, localIdentity: () => localKeyStore });
    const surface = mountPasskeyAccount(root, { client, onAuthenticated, onAccountState, onJoinWorld: vi.fn() });
    await vi.waitFor(() => expect(buttonByText(root, "清理失效会话")).toBeDefined());
    expect(root.textContent).toContain("上次登录已失效");
    expect(root.textContent).toContain("会话过期不代表账号已删除");
    expect(create).not.toHaveBeenCalled();
    buttonByText(root, "免邮箱创建账号").click();
    await vi.waitFor(() => expect(root.getAttribute("aria-busy")).toBe("false"));
    expect(root.textContent).toContain("创建通行密钥注册挑战");
    expect(root.textContent).toContain("/passkeys/registration/options");
    expect(root.textContent).toContain("session_expired");
    expect(root.textContent).toContain("HTTP 401");
    expect(root.textContent).toContain("诊断编号 diag-reg-stale-1");
    expect(buttonByText(root, "清理失效会话")).toBeDefined();
    buttonByText(root, "清理失效会话").click();
    await vi.waitFor(() => expect(root.getAttribute("aria-busy")).toBe("false"));
    expect(hasSidCookie).toBe(false);
    expect(buttonByText(root, "清理失效会话")).toBeUndefined();
    expect(root.textContent).toContain("失效会话已清理");
    expect(localKeyStore.publicKeyHex).toBe("aa".repeat(32));
    expect(localKeyStore.wipeCalled).toBe(false);
    buttonByText(root, "免邮箱创建账号").click();
    await vi.waitFor(() => expect(root.getAttribute("aria-busy")).toBe("false"));
    expect(root.textContent).toContain("新玩家 001");
    expect(onAuthenticated).toHaveBeenCalledWith(signedInAccount);
    expect(onAccountState).toHaveBeenLastCalledWith({ signedIn: true, accountId: "account-new-1" });
    expect(postCalls.map((item) => item.url)).toEqual([
      "/api/public/hosted-account/v2/passkeys/registration/options",
      "/api/public/hosted-account/v2/logout",
      "/api/public/hosted-account/v2/passkeys/registration/options",
      "/api/public/hosted-account/v2/passkeys/registration/complete",
    ]);
    surface.dispose();
  });

  it("re-queries /session on 409 already_authenticated and syncs the active account instead of dead-ending", async () => {
    const root = document.createElement("section");
    let tabBSignedIn = false;
    const activeAccount = { account_id: "acct-tab-b", display_name: "标签页 B 玩家" };
    const fetch = vi.fn(async (url) => {
      if (url.endsWith("/capabilities")) {
        return capsReply(tabBSignedIn ? "tab-b-csrf" : "anon-csrf", tabBSignedIn);
      }
      if (url.endsWith("/session")) {
        return tabBSignedIn
          ? authedSessionReply(activeAccount)
          : expiredSessionReply();
      }
      if (url.endsWith("/passkeys/registration/options")) {
        return jsonReply(409, { api_version: 2, ok: false, error_code: "already_authenticated", diagnostic_id: "diag-409-sync" });
      }
      if (url.includes("/credentials") || url.includes("/sessions")) return jsonReply(200, { credentials: [], sessions: [], next_cursor: null });
      throw new Error(`unexpected ${url}`);
    });
    const onAuthenticated = vi.fn();
    const onAccountState = vi.fn();
    const client = createPasskeyAccountClient({ fetch, credentials: { create: vi.fn() } });
    const surface = mountPasskeyAccount(root, { client, onAuthenticated, onAccountState, onJoinWorld: vi.fn() });
    await vi.waitFor(() => expect(buttonByText(root, "免邮箱创建账号")?.disabled).toBe(false));
    tabBSignedIn = true;
    buttonByText(root, "免邮箱创建账号").click();
    await vi.waitFor(() => expect(root.getAttribute("aria-busy")).toBe("false"));
    expect(root.textContent).toContain("标签页 B 玩家");
    expect(root.textContent).toContain("已有有效登录会话，已同步当前账号");
    expect(buttonByText(root, "进入世界")).toBeDefined();
    expect(onAuthenticated).toHaveBeenCalledWith(activeAccount);
    expect(onAccountState).toHaveBeenLastCalledWith({ signedIn: true, accountId: "acct-tab-b" });
    surface.dispose();
  });

  it("offers manual session re-check without looping when 409 already_authenticated cannot confirm a valid session", async () => {
    const root = document.createElement("section");
    let sessionChecks = 0;
    let canResolveAccount = false;
    let initial = true;
    const fetch = vi.fn(async (url) => {
      if (url.endsWith("/capabilities")) {
        return capsReply("csrf-1", false);
      }
      if (url.endsWith("/session")) {
        if (initial) {
          initial = false;
          return expiredSessionReply();
        }
        sessionChecks += 1;
        return canResolveAccount
          ? authedSessionReply({ account_id: "acct-recovered", display_name: "恢复确认玩家" })
          : jsonReply(503, { api_version: 2, ok: false, error_code: "identity_store_unavailable", diagnostic_id: "diag-503-session" });
      }
      if (url.endsWith("/passkeys/registration/options")) {
        return jsonReply(409, { api_version: 2, ok: false, error_code: "already_authenticated", diagnostic_id: "diag-409-unconfirmed" });
      }
      if (url.includes("/credentials") || url.includes("/sessions")) return jsonReply(200, { credentials: [], sessions: [], next_cursor: null });
      throw new Error(`unexpected ${url}`);
    });
    const surface = mountPasskeyAccount(root, { client: createPasskeyAccountClient({ fetch, credentials: { create: vi.fn() } }) });
    await vi.waitFor(() => expect(buttonByText(root, "免邮箱创建账号")?.disabled).toBe(false));
    buttonByText(root, "免邮箱创建账号").click();
    await vi.waitFor(() => expect(root.getAttribute("aria-busy")).toBe("false"));
    expect(sessionChecks).toBe(1);
    expect(root.textContent).toContain("already_authenticated");
    expect(root.textContent).toContain("diag-409-unconfirmed");
    expect(root.textContent).toContain("identity_store_unavailable");
    expect(buttonByText(root, "重新确认当前登录会话")).toBeDefined();
    buttonByText(root, "重新确认当前登录会话").click();
    await vi.waitFor(() => expect(root.getAttribute("aria-busy")).toBe("false"));
    expect(sessionChecks).toBe(2);
    expect(buttonByText(root, "重新确认当前登录会话")).toBeDefined();
    canResolveAccount = true;
    buttonByText(root, "重新确认当前登录会话").click();
    await vi.waitFor(() => expect(root.getAttribute("aria-busy")).toBe("false"));
    expect(root.textContent).toContain("恢复确认玩家");
    surface.dispose();
  });

  it("protects Tab B's newly signed-in session when Tab A confirms stale cleanup late (pinned CSRF prevents revoking Tab B)", async () => {
    const browserJar = {
      sid: "stale-sid-token",
      validSessions: new Map(),
      csrf() { return !this.sid ? "preauth-csrf" : (this.validSessions.get(this.sid)?.csrf || `csrf-for-${this.sid}`); },
    };
    const logoutAttempts = [];
    const sharedFetch = vi.fn(async (url, init = {}) => {
      const currentCsrf = browserJar.csrf();
      if (init.method === "POST" && init.headers["X-Oasis7-CSRF"] !== currentCsrf) {
        if (url.endsWith("/logout")) logoutAttempts.push({ rejected: true, sentCsrf: init.headers["X-Oasis7-CSRF"], expectedCsrf: currentCsrf });
        return jsonReply(403, { api_version: 2, ok: false, error_code: "csrf_failed", diagnostic_id: "diag-multitab-csrf" });
      }
      if (url.endsWith("/capabilities")) {
        return capsReply(currentCsrf, Boolean(browserJar.sid));
      }
      if (url.endsWith("/session")) {
        const active = browserJar.sid ? browserJar.validSessions.get(browserJar.sid) : null;
        return active
          ? authedSessionReply(active.account)
          : expiredSessionReply();
      }
      if (url.endsWith("/passkeys/authentication/options")) {
        return jsonReply(200, { api_version: 2, ok: true, ceremony_id: "A".repeat(43), operation_id: "A".repeat(43), options: { publicKey: { challenge: "AQ", allowCredentials: [] } } });
      }
      if (url.endsWith("/passkeys/authentication/complete")) {
        browserJar.sid = "tab-b-fresh-sid";
        const account = { account_id: "acct-tab-b", display_name: "Tab B 已登录玩家" };
        browserJar.validSessions.set("tab-b-fresh-sid", { csrf: "csrf-for-tab-b-fresh-sid", account });
        return jsonReply(200, { api_version: 2, ok: true, phase: "authenticated", account });
      }
      if (url.endsWith("/logout")) {
        logoutAttempts.push({ rejected: false, sentCsrf: init.headers["X-Oasis7-CSRF"] });
        browserJar.validSessions.delete(browserJar.sid);
        browserJar.sid = null;
        return jsonReply(200, { api_version: 2, ok: true });
      }
      if (url.includes("/credentials") || url.includes("/sessions")) return jsonReply(200, { credentials: [], sessions: [], next_cursor: null });
      throw new Error(`unexpected ${url}`);
    });
    const rootA = document.createElement("section");
    const tabAAuth = vi.fn();
    const surfaceA = mountPasskeyAccount(rootA, { client: createPasskeyAccountClient({ fetch: sharedFetch }), onAuthenticated: tabAAuth });
    await vi.waitFor(() => expect(buttonByText(rootA, "清理失效会话")).toBeDefined());
    expect(rootA.textContent).toContain("上次登录已失效");
    const rootB = document.createElement("section");
    const clientB = createPasskeyAccountClient({ fetch: sharedFetch, credentials: { get: vi.fn(async () => mockAssertedPasskey(9)) } });
    const surfaceB = mountPasskeyAccount(rootB, { client: clientB });
    await vi.waitFor(() => expect(buttonByText(rootB, "使用通行密钥登录")?.disabled).toBe(false));
    buttonByText(rootB, "使用通行密钥登录").click();
    await vi.waitFor(() => expect(rootB.textContent).toContain("Tab B 已登录玩家"));
    buttonByText(rootA, "清理失效会话").click();
    await vi.waitFor(() => expect(rootA.getAttribute("aria-busy")).toBe("false"));
    expect(logoutAttempts).toEqual([
      { rejected: true, sentCsrf: "csrf-for-stale-sid-token", expectedCsrf: "csrf-for-tab-b-fresh-sid" },
    ]);
    expect(browserJar.sid).toBe("tab-b-fresh-sid");
    expect(browserJar.validSessions.has("tab-b-fresh-sid")).toBe(true);
    expect(rootA.textContent).toContain("其他标签页已完成新登录，已停止旧会话清理并同步当前账号");
    expect(rootA.textContent).toContain("Tab B 已登录玩家");
    expect(tabAAuth).toHaveBeenCalledWith({ account_id: "acct-tab-b", display_name: "Tab B 已登录玩家" });
    await surfaceB.refresh();
    expect(rootB.textContent).toContain("Tab B 已登录玩家");
    surfaceA.dispose();
    surfaceB.dispose();
  });

  it("keeps cleanup retryable without looping when /logout fails and distinguishes registration vs login stages", async () => {
    const root = document.createElement("section");
    let logoutCalls = 0;
    const fetch = vi.fn(async (url) => {
      if (url.endsWith("/capabilities")) {
        return capsReply("stale-csrf", true);
      }
      if (url.endsWith("/session")) return expiredSessionReply();
      if (url.endsWith("/logout")) {
        logoutCalls += 1;
        return jsonReply(503, { api_version: 2, ok: false, error_code: "identity_store_unavailable", diagnostic_id: "diag-logout-503" });
      }
      throw new Error(`unexpected ${url}`);
    });
    const surface = mountPasskeyAccount(root, { client: createPasskeyAccountClient({ fetch }) });
    await vi.waitFor(() => expect(buttonByText(root, "清理失效会话")).toBeDefined());
    buttonByText(root, "清理失效会话").click();
    await vi.waitFor(() => expect(root.getAttribute("aria-busy")).toBe("false"));
    expect(logoutCalls).toBe(1);
    expect(root.textContent).toContain("清理登录会话");
    expect(root.textContent).toContain("服务故障不代表账号丢失");
    expect(root.textContent).toContain("diag-logout-503");
    expect(buttonByText(root, "清理失效会话")).toBeDefined();
    surface.dispose();
    const regOptsNotice = accountErrorNotice({ code: "already_authenticated", status: 409, endpoint: "/passkeys/registration/options", diagnostic_id: "diag-opt-1" });
    const regCompleteNotice = accountErrorNotice({ code: "already_authenticated", status: 409, endpoint: "/passkeys/registration/complete", diagnostic_id: "diag-cmp-2" });
    const loginCompleteNotice = accountErrorNotice({ code: "authentication_failed", status: 401, endpoint: "/passkeys/authentication/complete", diagnostic_id: "diag-auth-3" });
    expect(regOptsNotice).toContain("创建通行密钥注册挑战");
    expect(regOptsNotice).toContain("（/passkeys/registration/options）");
    expect(regOptsNotice).toContain("already_authenticated；HTTP 409；诊断编号 diag-opt-1");
    expect(regCompleteNotice).toContain("提交通行密钥注册");
    expect(regCompleteNotice).toContain("（/passkeys/registration/complete）");
    expect(regCompleteNotice).toContain("already_authenticated；HTTP 409；诊断编号 diag-cmp-2");
    expect(loginCompleteNotice).toContain("提交通行密钥认证");
    expect(loginCompleteNotice).toContain("（/passkeys/authentication/complete）");
    expect(loginCompleteNotice).toContain("未绑定的密钥不会创建账号");
    expect(loginCompleteNotice).toContain("可通过已登记的恢复入口找回或创建新账号");
    expect(loginCompleteNotice).toContain("authentication_failed；HTTP 401；诊断编号 diag-auth-3");
  });

  it("never captures Tab B's fresh CSRF when Tab B signs in right after Tab A's registration 401 or mid-refresh", async () => {
    const browserJar = {
      sid: null,
      validSessions: new Map(),
      csrf() { return !this.sid ? "preauth-csrf" : (this.validSessions.get(this.sid)?.csrf || `csrf-for-${this.sid}`); },
    };
    const logoutAttempts = [];
    const fetch = vi.fn(async (url, init = {}) => {
      const currentCsrf = browserJar.csrf();
      if (init.method === "POST" && init.headers["X-Oasis7-CSRF"] !== currentCsrf) {
        if (url.endsWith("/logout")) logoutAttempts.push({ rejected: true, sentCsrf: init.headers["X-Oasis7-CSRF"], expectedCsrf: currentCsrf });
        return jsonReply(403, { api_version: 2, ok: false, error_code: "csrf_failed" });
      }
      if (url.endsWith("/capabilities")) {
        return capsReply(currentCsrf, Boolean(browserJar.sid));
      }
      if (url.endsWith("/session")) {
        const active = browserJar.sid ? browserJar.validSessions.get(browserJar.sid) : null;
        return active
          ? authedSessionReply(active.account)
          : expiredSessionReply();
      }
      if (url.endsWith("/passkeys/registration/options")) {
        // Tab A sent registration with a stale SID; immediately as it returns 401, Tab B completes login!
        browserJar.sid = "tab-b-live-sid";
        browserJar.validSessions.set("tab-b-live-sid", {
          csrf: "csrf-for-tab-b-live-sid",
          account: { account_id: "acct-b-race", display_name: "竞态保护玩家 B" },
        });
        return jsonReply(401, { api_version: 2, ok: false, error_code: "session_expired", diagnostic_id: "diag-race-401" });
      }
      if (url.endsWith("/logout")) {
        logoutAttempts.push({ rejected: false, sentCsrf: init.headers["X-Oasis7-CSRF"] });
        browserJar.validSessions.delete(browserJar.sid);
        browserJar.sid = null;
        return jsonReply(200, { api_version: 2, ok: true });
      }
      if (url.includes("/credentials") || url.includes("/sessions")) return jsonReply(200, { credentials: [], sessions: [], next_cursor: null });
      throw new Error(`unexpected ${url}`);
    });
    const root = document.createElement("section");
    const surface = mountPasskeyAccount(root, { client: createPasskeyAccountClient({ fetch, credentials: { create: vi.fn() } }) });
    await vi.waitFor(() => expect(buttonByText(root, "免邮箱创建账号")?.disabled).toBe(false));
    // Stale cookie appears in shared jar before Tab A clicks register; registration returns 401 and Tab B signs in right then.
    browserJar.sid = "transient-stale-sid";
    buttonByText(root, "免邮箱创建账号").click();
    await vi.waitFor(() => expect(root.getAttribute("aria-busy")).toBe("false"));
    expect(buttonByText(root, "清理失效会话")).toBeDefined();
    // Clicking cleanup MUST use transient-stale-sid's CSRF (never Tab B's fresh CSRF), protecting Tab B and syncing its account!
    buttonByText(root, "清理失效会话").click();
    await vi.waitFor(() => expect(root.getAttribute("aria-busy")).toBe("false"));
    expect(logoutAttempts).toEqual([
      { rejected: true, sentCsrf: "csrf-for-transient-stale-sid", expectedCsrf: "csrf-for-tab-b-live-sid" },
    ]);
    expect(browserJar.validSessions.has("tab-b-live-sid")).toBe(true);
    expect(root.textContent).toContain("竞态保护玩家 B");
    surface.dispose();
    // Out-of-order refresh race: initial /session observes stale cookie and settles AFTER /capabilities observes Tab B's login.
    let releaseDelayedStaleSession;
    const delayedStale = new Promise((done) => { releaseDelayedStaleSession = done; });
    let sessionCallCount = 0;
    const root2 = document.createElement("section");
    const outOfOrderFetch = vi.fn(async (url) => {
      if (url.endsWith("/capabilities")) return capsReply("csrf-for-tab-b-live-sid", true);
      if (url.endsWith("/session")) {
        sessionCallCount += 1;
        if (sessionCallCount === 1) { await delayedStale; return expiredSessionReply(); }
        return authedSessionReply({ account_id: "acct-b-race", display_name: "乱序刷新保护玩家 B" });
      }
      if (url.includes("/credentials") || url.includes("/sessions")) return jsonReply(200, { credentials: [], sessions: [], next_cursor: null });
      throw new Error(`unexpected ${url}`);
    });
    const surface2 = mountPasskeyAccount(root2, { client: createPasskeyAccountClient({ fetch: outOfOrderFetch }) });
    await Promise.resolve();
    releaseDelayedStaleSession();
    await vi.waitFor(() => expect(root2.textContent).toContain("乱序刷新保护玩家 B"));
    expect(buttonByText(root2, "清理失效会话")).toBeUndefined();
    surface2.dispose();
  });
});
