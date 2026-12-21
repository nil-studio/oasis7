import { describe, expect, it, vi } from "vitest";
import { fireEvent, waitFor } from "@solidjs/testing-library";
import { webcrypto } from "node:crypto";
import { createViewerLocalEntry } from "./viewer_local_entry.js";
import { createBrowserLocalIdentity } from "./browser_local_identity.js";
import { createPasskeyAccountClient, mountPasskeyAccount } from "./viewer_passkey_account_module.js";

const prefix = "/api/public/hosted-account/v2";
const origin = "https://game.example", namespace = "test-v1";
const action = "A".repeat(43), challenge = "B".repeat(43), ceremony = "C".repeat(43);
const path = "/passkeys/registration";
async function fixture() {
  const records = new Map();
  const storage = {
    async get(k) { return structuredClone(records.get(k)); },
    async update(k, f) { const value = f(structuredClone(records.get(k))); records.set(k, structuredClone(value)); return value; },
  };
  const localIdentity = { location: { origin }, cryptoImpl: webcrypto, storage };
  const store = createBrowserLocalIdentity({ ...localIdentity, namespace });
  const owner = await store.getOrCreate();
  const calls = [], posts = [];
  const s = { account: "mine", state: "local_only", method: "browser_local", enabled: true,
    pending: "pending", submit: "ok", cancel: "cancelled", calls, posts, store, records, owner };
  const credentials = { create: vi.fn(async () => {
    s.onCreate?.();
    if (s.cancelPrompt) throw new DOMException("cancelled", "NotAllowedError");
    return { id: "new", rawId: Uint8Array.of(1), type: "public-key",
      response: { clientDataJSON: Uint8Array.of(2), attestationObject: Uint8Array.of(3) } };
  }) };
  s.credentials = credentials;
  const fetch = async (url, init) => {
    const route = url.slice(prefix.length), body = init.body && JSON.parse(init.body);
    calls.push(route);
    if (body) posts.push({ route, body, csrf: init.headers["X-Oasis7-CSRF"] });
    const reply = value => ({ ok: true, json: async () => ({ api_version: 2, ok: true, ...value }) });
    const account = () => ({ account_id: s.account, protection: s.state, first_bind_pending: s.stillOpen });
    const expires_at = Date.now() + 120_000;
    if (route === "/capabilities") return reply({ csrf_token: "csrf", registration_enabled: false,
      passkey: { available: true }, local_identity: { available: true, first_bind_available: s.enabled,
        algorithm: "Ed25519", protocol_version: 1, namespace, origins: [origin],
        options_path: prefix + "/local-identity/options", complete_path: prefix + "/local-identity/complete",
        enrollment_enabled: false, session_cookie_present: !s.expired } });
    if (route === "/session" && s.expired) return { status: 401, ok: false, json: async () =>
      ({ api_version: 2, ok: false, error_code: "session_expired" }) };
    if (route === "/session") return reply({ authentication: { state: "authenticated", method: s.method }, account: account() });
    if (route === "/credentials" || route === "/sessions") return reply({ credentials: [], sessions: [] });
    if (route === "/actions") return reply({ action_id: action, expires_at });
    if (route === "/local-identity/options") return reply({ challenge: { intent: s.intent || "first_bind", origin,
      namespace, public_key: body.public_key, operation_id: challenge, nonce: "ab".repeat(32) }, expires_at });
    if (route === "/local-identity/complete") return reply({ phase: "first_bind_authorized", action_id: s.otherAction || action });
    if (route === path + "/options") return reply({ ceremony_id: ceremony, operation_id: ceremony, expires_at,
      options: { publicKey: { challenge: "YQ", user: { id: "Yg" } } } });
    if (route === path + "/complete") {
      if (s.submit === "rotated") { s.state = "protected"; s.expired = true; throw new Error("lost response"); }
      if (s.submit === "lost") throw new Error("offline");
      s.state = "protected";
      return reply({ phase: "account_protected", account: account() });
    }
    if (route === "/ceremonies/" + ceremony + "/cancel") return reply({ phase: s.cancel });
    if (route === "/operations/" + ceremony && s.gc) return { status: 401, ok: false, json: async () => ({ api_version: 2, ok: false, error_code: s.gc }) };
    if (route === "/operations/" + ceremony) return reply({ phase: s.pending, session_matches: s.matches !== false });
    throw new Error("unexpected route: " + route);
  };
  s.open = () => createPasskeyAccountClient({ fetch, credentials, localIdentity });
  return s;
}

describe("first passkey on the original local account", () => {
  it("binds only the first passkey when enrollment is closed and retires only the verified local key", async () => {
    const s = await fixture();
    expect(await s.open().firstBind("protect", "mine")).toBe("protected");
    expect(s.posts.map(x => x.route)).toEqual(["/actions", "/local-identity/options", "/local-identity/complete", path + "/options", path + "/complete"]);
    expect(s.posts.every(x => x.csrf === "csrf")).toBe(true);
    expect(s.posts[0].body).toEqual({ action_type: "first_bind" });
    expect(s.posts[1].body).toEqual({ intent: "first_bind", public_key: s.owner.publicKeyHex, action_id: action });
    expect(s.posts[2].body).toEqual({ operation_id: challenge, signature: expect.stringMatching(/^[0-9a-f]{128}$/) });
    expect(s.posts[3].body).toEqual({ intent: "first_bind", action_id: action });
    expect(s.posts[4].body).toMatchObject({ ceremony_id: ceremony, operation_id: ceremony, response: { id: "new" } });
    await expect(s.store.getOrCreate()).rejects.toMatchObject({ code: "local_identity_retired" });
    expect(s.calls.at(-1)).toBe("/session");
  });
  it.each([{ state: "protected" }, { account: "different" }, { enabled: false }, { method: "passkey" }])(
    "never starts on another account, a protected account or missing capability %#", async patch => {
      const s = Object.assign(await fixture(), patch);
      expect(await s.open().firstBind("protect", "mine")).not.toBe("protected");
      expect(s.posts).toHaveLength(0);
    });
  it.each([{ intent: "resume" }, { otherAction: "denied" }])("rejects a substituted challenge or authorization %#", async patch => {
    const s = Object.assign(await fixture(), patch);
    expect(await s.open().firstBind("protect", "mine")).not.toBe("protected");
    expect(s.credentials.create).not.toHaveBeenCalled();
    expect((await s.store.getExisting()).publicKeyHex).toBe(s.owner.publicKeyHex);
  });
  it("never creates a replacement local key", async () => {
    const s = await fixture(); s.records.clear();
    expect(await s.open().firstBind("protect", "mine")).toBe("identity_missing");
    expect(s.posts).toHaveLength(0); expect(s.records.size).toBe(0);
  });
  it("confirms cancellation with the original ceremony, preserving the local account", async () => {
    const s = await fixture(); s.cancelPrompt = true;
    expect(await s.open().firstBind("protect", "mine")).toBe("cancelled");
    expect(s.posts.at(-1).route).toBe("/ceremonies/" + ceremony + "/cancel");
    expect((await s.store.getExisting()).publicKeyHex).toBe(s.owner.publicKeyHex);
    expect(s.calls).not.toContain(path + "/complete");
  });
  it("blocks completion after a switch while the platform prompt is open", async () => {
    const s = await fixture(); s.onCreate = () => { s.account = "different"; };
    expect(await s.open().firstBind("protect", "mine")).not.toBe("protected");
    expect(s.calls).not.toContain(path + "/complete");
    expect((await s.store.getExisting()).publicKeyHex).toBe(s.owner.publicKeyHex);
  });
  it("retains an ambiguous operation across reload and only queries the original before clearing the key", async () => {
    const s = await fixture(); s.submit = "lost";
    expect(await s.open().firstBind("protect", "mine")).toBe("pending");
    const count = s.posts.length;
    expect(await s.open().firstBind("protect", "mine")).toBe("pending");
    s.pending = "consumed"; s.matches = false;
    expect(await s.open().firstBind("lookup", "mine")).not.toBe("protected");
    expect((await s.store.getExisting()).publicKeyHex).toBe(s.owner.publicKeyHex);
    s.matches = true; s.state = "protected";
    expect(await s.open().firstBind("lookup", "mine")).toBe("protected");
    expect(s.posts).toHaveLength(count);
    expect(s.calls).toContain("/operations/" + ceremony);
    expect(s.credentials.create).toHaveBeenCalledTimes(1);
  });
  it("recovers the receipt after cookie rotation and explicit passkey login to the same account", async () => {
    const s = await fixture(), root = document.createElement("div");
    const mount = () => mountPasskeyAccount(root, { client: s.open() });
    const button = title => [...root.querySelectorAll("button")].find(el => el.textContent === title);
    s.submit = "rotated";
    let panel = mount();
    try {
      await waitFor(() => expect(button("用通行密钥保护当前账号")?.disabled).toBe(false));
      fireEvent.click(button("用通行密钥保护当前账号"));
      await waitFor(() => expect(root.textContent).toContain("请用刚创建的通行密钥登录"));
      expect(root.querySelector("button").textContent).toBe("使用通行密钥登录");
      expect((await s.store.getExisting()).publicKeyHex).toBe(s.owner.publicKeyHex);
      panel.dispose();
      s.expired = false; s.method = "passkey"; s.pending = "consumed"; s.account = "different";
      panel = mount();
      await waitFor(() => expect(button("退出登录")).toBeDefined());
      expect(button("核对上次保护结果")).toBeUndefined();
      panel.dispose();
      s.account = "mine"; panel = mount();
      await waitFor(() => expect(button("核对上次保护结果")?.disabled).toBe(false));
      expect(button("用通行密钥保护当前账号")).toBeUndefined();
      fireEvent.click(button("核对上次保护结果"));
      await waitFor(() => expect(root.textContent).toContain("已保护原账号"));
      expect(s.posts).toHaveLength(5);
      await expect(s.store.getExisting()).rejects.toMatchObject({ code: "local_identity_retired" });
    } finally { panel.dispose(); }
  });
  it("never erases a replacement key after an ambiguous response", async () => {
    const s = await fixture(); s.submit = "lost";
    expect(await s.open().firstBind("protect", "mine")).toBe("pending");
    for (const key of s.records.keys()) if (key.startsWith("local-identity-v1:")) s.records.delete(key);
    const replacement = await s.store.getOrCreate();
    s.pending = "consumed"; s.state = "protected";
    expect(await s.open().firstBind("lookup", "mine")).toBe("cleanup");
    expect((await s.store.getExisting()).publicKeyHex).toBe(replacement.publicKeyHex);
  });
  it("keeps an unsent prompt interruption retryable after the original account returns", async () => {
    const s = await fixture();
    s.onCreate = () => { s.account = "different"; };
    await s.open().firstBind("protect", "mine");
    s.onCreate = null; s.account = "mine";
    expect(await s.open().firstBind("lookup", "mine")).toBe("none");
    expect(await s.open().firstBind("protect", "mine")).toBe("protected");
  });
  it("offers only passkey sign-in after retirement without a session cookie", async () => {
    const s = await fixture();
    expect(await s.open().firstBind("protect", "mine")).toBe("protected");
    s.expired = true;
    const entry = createViewerLocalEntry({ client: s.open(), location: { origin },
      storage: { get: async k => structuredClone(s.records.get(k)) } });
    for (const mode of ["inspect", "enroll", "resume"]) {
      expect(await entry.run(mode)).toEqual({ phase: "local_identity_retired", nextAction: "passkey_login" });
    }
    entry.close();
    expect(s.posts).toHaveLength(5);
  });
  it.each([
    [undefined, "authentication_failed", "pending"], [true, "authentication_failed", "pending"],
    [false, "different_error", "pending"], [false, "authentication_failed", "not_applied"],
  ])("releases an expired reference only after explicit authoritative evidence %#", async (stillOpen, gc, expected) => {
    const s = await fixture(); s.submit = "lost";
    expect(await s.open().firstBind("protect", "mine")).toBe("pending");
    s.stillOpen = stillOpen; s.gc = gc;
    expect(await s.open().firstBind("lookup", "mine")).toBe(expected);
    expect(s.posts).toHaveLength(5);
    expect((await s.store.getExisting()).publicKeyHex).toBe(s.owner.publicKeyHex);
  });
  it("offers protection in the account panel without entering or taking over a world", async () => {
    const s = await fixture(), root = document.createElement("div"), onJoinWorld = vi.fn(), onAuthenticated = vi.fn();
    const panel = mountPasskeyAccount(root, { client: s.open(), onJoinWorld, onAuthenticated });
    const button = () => [...root.querySelectorAll("button")].find(el => el.textContent === "用通行密钥保护当前账号");
    try {
      await waitFor(() => expect(button()?.disabled).toBe(false));
      expect(root.textContent).toContain("不会合并");
      expect(root.textContent).not.toContain("核对上次保护结果");
      expect(s.posts).toHaveLength(0);
      fireEvent.click(button());
      await waitFor(() => expect(root.textContent).toContain("已保护原账号"));
      expect(button()).toBeUndefined();
      expect(root.textContent).not.toContain("核对上次保护结果");
      expect(onJoinWorld).not.toHaveBeenCalled(); expect(onAuthenticated).not.toHaveBeenCalled();
      expect(s.calls.some(r => /world|reauth/.test(r))).toBe(false);
    } finally { panel.dispose(); }
  });
});
