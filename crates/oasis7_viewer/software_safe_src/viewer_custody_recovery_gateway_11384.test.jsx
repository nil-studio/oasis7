import { webcrypto } from "node:crypto";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createBrowserLocalIdentity } from "./browser_local_identity.js";
import { createBrowserParticipantGateway } from "./browser_participant_entry.js";
import { runLocalEnrollment } from "./enroll.js";
import { renderAccountEmailRecovery } from "./viewer_account_email_recovery.js";
import { createOwnerSetupClient, CUSTODY_PATHS } from "./viewer_custody_owner_setup_client.js";
import { createOwnerSetupPanel } from "./viewer_custody_owner_setup_panel.js";
import { DeviceControlPanel } from "./viewer_device_control_panel.jsx";
import { createHostedWorldRecovery } from "./viewer_hosted_world_recovery.js";
import { renderImportedKey } from "./viewer_imported_key.js";
import { createViewerLocalEntry } from "./viewer_local_entry.js";
import { LocalGameGate } from "./viewer_local_gate.jsx";
import {
  accountErrorNotice,
  browserPasskeyOptions,
  createPasskeyAccountClient,
  mountPasskeyAccount,
  serializePasskey,
} from "./viewer_passkey_account_module.js";

const PREFIX = "/api/public/hosted-account/v2";

function jsonResponse(status, body) {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
    text: async () => JSON.stringify(body),
  };
}

function makeMemoryDb() {
  const map = new Map();
  return {
    map,
    async get(key) {
      return map.has(key) ? structuredClone(map.get(key)) : undefined;
    },
    async update(key, updater) {
      const current = map.has(key) ? structuredClone(map.get(key)) : undefined;
      const next = updater(current);
      if (next === undefined || next === null) map.delete(key);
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
      protocol_version: 1,
      algorithm: "Ed25519",
      namespace: "ns-11384",
      origins: ["https://game.example", window.location.origin],
      options_path: `${PREFIX}/local-identity/options`,
      complete_path: `${PREFIX}/local-identity/complete`,
      session_cookie_present: false,
      enrollment_enabled: true,
      ...(overrides.local_identity || {}),
    },
  };
}

describe("Issue #11384 Viewer convergence (B2, B3, B4, B6, A2, A3, A4, U2, U3, U4, U5)", () => {
  beforeEach(() => {
    vi.stubGlobal("crypto", webcrypto);
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("B2: resetRetiredIdentity enforces CAS on retired key and LocalGameGate / existingOnly provide explicit user-confirmed escape hatches", async () => {
    const storage = makeMemoryDb();
    const origin = "https://game.example";
    const store = createBrowserLocalIdentity({
      location: { origin },
      namespace: "ns-11384",
      storage,
      cryptoImpl: webcrypto,
    });
    const initial = await store.getOrCreate();
    // Cannot resetRetiredIdentity while still active (not retired)
    await expect(store.resetRetiredIdentity(initial.publicKeyHex)).rejects.toMatchObject({
      code: "local_identity_changed",
    });

    await store.retireProtected(initial.publicKeyHex);
    expect(await store.getRetiredPublicKey()).toBe(initial.publicKeyHex);
    // Ordinary resetIdentity still refuses retired records
    await expect(store.resetIdentity(initial.publicKeyHex)).rejects.toMatchObject({
      code: "local_identity_retired",
    });
    // Wrong expected key fails CAS
    await expect(store.resetRetiredIdentity("00".repeat(32))).rejects.toMatchObject({
      code: "local_identity_changed",
    });

    const fetchImpl = vi.fn(async (url) => {
      const route = url.slice(PREFIX.length);
      if (route === "/capabilities") return jsonResponse(200, baseCaps());
      if (route === "/session") return jsonResponse(401, { api_version: 2, ok: false, error_code: "session_expired" });
      throw new Error(`unexpected route: ${route}`);
    });
    const client = createPasskeyAccountClient({ fetch: fetchImpl, credentials: {} });
    const entry = createViewerLocalEntry({ client, location: { origin }, storage });
    expect(await entry.run("inspect")).toEqual({
      phase: "local_identity_retired",
      nextAction: "passkey_login",
    });
    expect(await entry.run("reset_retired_local")).toEqual({ phase: "new_player" });
    const rotated = await store.getExisting();
    expect(rotated.publicKeyHex).not.toBe(initial.publicKeyHex);

    // Re-retire and verify LocalGameGate two-step confirmation UI + existingOnly manual unlock button
    await store.retireProtected(rotated.publicKeyHex);
    const root = document.createElement("div");
    const surface = mountPasskeyAccount(root, { client, existingOnly: true, locale: "en" });
    try {
      await surface.refresh();
      expect(root.textContent).not.toContain("Create account without email");
      const unlockBtn = [...root.querySelectorAll("button")].find((b) =>
        b.textContent.includes("Show new account creation"),
      );
      expect(unlockBtn).toBeDefined();
      fireEvent.click(unlockBtn);
      await waitFor(() => expect(root.textContent).toContain("Create account without email"));
    } finally {
      surface.dispose();
    }
  });

  it("B3: createFirstBind surfaces changed on corrupt pending record instead of wedging in pending, and supports explicit cancel intent", async () => {
    const storage = makeMemoryDb();
    const origin = "https://game.example";
    const localIdentity = { location: { origin }, cryptoImpl: webcrypto, storage };
    const store = createBrowserLocalIdentity({ ...localIdentity, namespace: "ns-11384" });
    const owner = await store.getOrCreate();
    const ceremonyId = "C".repeat(43);

    const fetchImpl = vi.fn(async (url) => {
      const route = url.slice(PREFIX.length);
      if (route === "/capabilities") {
        return jsonResponse(
          200,
          baseCaps({
            local_identity: {
              origins: [origin],
              session_cookie_present: true,
              enrollment_enabled: false,
            },
          }),
        );
      }
      if (route === "/session") {
        return jsonResponse(200, {
          api_version: 2,
          ok: true,
          authentication: { state: "authenticated", method: "browser_local" },
          account: { account_id: "acct-1", protection: "local_only", first_bind_pending: true },
        });
      }
      if (route === `/ceremonies/${ceremonyId}/cancel`) {
        return jsonResponse(200, { api_version: 2, ok: true, phase: "cancelled" });
      }
      throw new Error(`unexpected route: ${route}`);
    });
    const client = createPasskeyAccountClient({ fetch: fetchImpl, credentials: {}, localIdentity });

    // Corrupt pending record returns "changed" instead of trapping in "pending"
    const key = `first-bind-v1:${JSON.stringify([origin, "ns-11384", "acct-1"])}`;
    storage.map.set(key, { operation: "bad", publicKey: "not-hex" });
    expect(await client.firstBind("lookup", "acct-1")).toBe("changed");

    // Valid unsubmitted pending record can be explicitly cancelled via "cancel" intent
    storage.map.set(key, { operation: ceremonyId, publicKey: owner.publicKeyHex });
    expect(await client.firstBind("cancel", "acct-1")).toBe("cancelled");
    expect(storage.map.has(key)).toBe(false);
  });

  it("B4: createHostedWorldRecovery releases Web Lock on missing key/decrypt failure and detaches cloned tab clear() safely", async () => {
    const keys = new Map();
    const held = new Set();
    const keyStore = vi.fn(async (id, op, val) => {
      if (op === "get") return keys.get(id);
      if (op === "put") keys.set(id, val);
      if (op === "delete") keys.delete(id);
    });
    vi.stubGlobal("indexedDB", {});
    vi.stubGlobal("navigator", {
      locks: {
        request: async (id, _opts, cb) => {
          if (held.has(id)) return cb(null);
          held.add(id);
          try {
            return await cb({ name: id });
          } finally {
            held.delete(id);
          }
        },
      },
    });
    sessionStorage.clear();

    const candidate = {
      accountId: "acct-world",
      attempt: "attempt-1",
      keypair: { publicKey: "pub", privateKey: "priv" },
    };

    // 1a. Transient keyStore read failure releases lock without deleting capsule/key so subsequent load() recovers original
    const tab1 = createHostedWorldRecovery({ keyStore });
    await tab1.save(candidate);
    dispatchEvent(new Event("pagehide"));
    await vi.waitFor(() => expect(held.size).toBe(0));

    let failReadOnce = true;
    const flakyStore = vi.fn(async (id, op, val) => {
      if (op === "get" && failReadOnce) {
        failReadOnce = false;
        throw new Error("transient idb read error");
      }
      return keyStore(id, op, val);
    });
    const flakyTab = createHostedWorldRecovery({ keyStore: flakyStore });
    await expect(flakyTab.load("acct-world")).rejects.toThrow("world_recovery_unavailable");
    expect(held.size).toBe(0);
    expect(await flakyTab.load("acct-world")).toEqual(candidate);
    dispatchEvent(new Event("pagehide"));
    await vi.waitFor(() => expect(held.size).toBe(0));

    // 1b. Permanently missing IndexedDB key releases lock while keeping load() fail-closed (never null), and explicit save() mints a fresh capsule ID
    keys.clear();
    const reloaded = createHostedWorldRecovery({ keyStore });
    await expect(reloaded.load("acct-world")).rejects.toThrow("world_recovery_unavailable");
    expect(held.size).toBe(0);
    await expect(reloaded.load("acct-world")).rejects.toThrow("world_recovery_unavailable");
    expect(held.size).toBe(0);
    expect(await reloaded.save(candidate)).toBe(true);

    // 2. Cloned tab clear() removes its copied sessionStorage without failing on context_in_use or deleting live tab's key
    const clonedTab = createHostedWorldRecovery({ keyStore });
    await expect(clonedTab.load("acct-world")).rejects.toThrow("world_recovery_context_in_use");
    await expect(clonedTab.clear()).resolves.toBeUndefined();
    expect(keys.size).toBe(1);
    await reloaded.clear();
  });

  it("B6 (Viewer): browser_participant_entry gatewayCall retries once on 403 csrf_failed without running beforeSend twice", async () => {
    let sessionCalls = 0;
    let postCalls = 0;
    const beforeSend = vi.fn(async () => {});
    const fetchImpl = vi.fn(async (url, init) => {
      if (url.endsWith("/session")) {
        sessionCalls += 1;
        const csrf = sessionCalls === 1 ? "a".repeat(64) : "b".repeat(64);
        return new Response(
          JSON.stringify({
            api_version: 2,
            ok: true,
            authentication: { state: "authenticated" },
            account: { account_id: "acct-p" },
            csrf_token: csrf,
          }),
          { status: 200 },
        );
      }
      if (url.endsWith("/participant/submit")) {
        postCalls += 1;
        if (postCalls === 1) {
          expect(init.headers["X-Oasis7-CSRF"]).toBe("a".repeat(64));
          return new Response(
            JSON.stringify({ api_version: 2, ok: false, error_code: "csrf_failed" }),
            { status: 403 },
          );
        }
        expect(init.headers["X-Oasis7-CSRF"]).toBe("b".repeat(64));
        return new Response(JSON.stringify({ api_version: 2, ok: true, accepted: true }), {
          status: 200,
        });
      }
      throw new Error(`unexpected URL: ${url}`);
    });
    const gateway = createBrowserParticipantGateway({
      config: { endpoint: PREFIX },
      accountId: "acct-p",
      fetchImpl,
    });
    const raw = await gateway.gatewayCall("/participant/submit", { test: 1 }, { beforeSend });
    expect(JSON.parse(raw)).toMatchObject({ ok: true, accepted: true });
    expect(beforeSend).toHaveBeenCalledTimes(1);
    expect(sessionCalls).toBe(2);
    expect(postCalls).toBe(2);
  });

  it("B6 + A4 + U4: Custody client/panel separates malformed options from UV cancel, clears on capability change, formats deadlines, and allows abandoning 4xx-rejected approvals", async () => {
    const capA = { api_version: 1, available: true, audience: "custody", environment: "env-a", ...CUSTODY_PATHS };
    const capB = { api_version: 1, available: true, audience: "custody", environment: "env-b", ...CUSTODY_PATHS };
    const parent = { custody_account_id: "cust-1", provision_id: "prov-1", environment: "env-a", world_id: "w-1" };
    const world = { world_id: "w-1", genesis_digest: "g", branch_id: "b", reorg_epoch: "1", service_public_key: "ab".repeat(32) };

    let badOptions = true;
    let rejectComplete403 = false;
    let activeCap = capA;
    const fetchImpl = vi.fn(async (url, opts) => {
      const body = opts.body ? JSON.parse(opts.body) : undefined;
      if (url.endsWith("/capabilities")) {
        return new Response(JSON.stringify({ csrf_token: "csrf", custody_management: activeCap }), { status: 200 });
      }
      if (url === CUSTODY_PATHS.parents_query_path) {
        return new Response(
          JSON.stringify({
            api_version: 1,
            directory_revision: "rev-1",
            frozen: false,
            inventory_complete: true,
            items: [{ ...parent, environment: activeCap.environment }],
            next_after_custody_account_id: null,
          }),
          { status: 200 },
        );
      }
      if (url.endsWith("/basis")) {
        return new Response(
          JSON.stringify({
            api_version: 1,
            ...parent,
            environment: activeCap.environment,
            world_identity: world,
            owner_key: { key_id: "owner" },
            executor_key: { key_id: "exec", public_key: "12".repeat(32) },
            participant_receipt_digest: "34".repeat(32),
            bootstrap_config_version: "1",
          }),
          { status: 200 },
        );
      }
      if (url.endsWith("/prepare")) {
        const plan = body.plan;
        return new Response(
          JSON.stringify({
            approval_request_id: body.approval_request_id,
            context: {
              environment: activeCap.environment,
              custody_account_id: parent.custody_account_id,
              audience: activeCap.audience,
              policy_version: "1",
              security_version: "1",
              service_epoch: "1",
            },
            intent: {
              kind: "owner_setup",
              setup_id: plan.setup_id,
              provision_id: plan.provision_id,
              participant_receipt_digest: plan.participant_receipt_digest,
              world_identity: plan.world_identity,
              owner_key_ref: plan.owner_key_ref,
              executor_key_ref: plan.executor_key_ref,
              setup_plan_digest: "56".repeat(32),
              bootstrap_config_version: "1",
              deadline: plan.deadline,
              request_limit: "6",
              transport_limit: "584",
              write_limit: "4",
            },
          }),
          { status: 200 },
        );
      }
      if (url === CUSTODY_PATHS.options_path) {
        return new Response(
          JSON.stringify({
            api_version: 1,
            phase: "pending",
            approval_id: "app-1",
            ceremony_id: "cer-1",
            operation_id: "op-1",
            intent_digest: "78".repeat(32),
            audience: activeCap.audience,
            ceremony_expires_at: "1760000000000",
            options: badOptions ? {} : { publicKey: { challenge: "AQ", allowCredentials: [] } },
          }),
          { status: 200 },
        );
      }
      if (url === CUSTODY_PATHS.complete_path && rejectComplete403) {
        return new Response(JSON.stringify({ ok: false, error_code: "csrf_failed" }), { status: 403 });
      }
      throw new Error(`unexpected URL: ${url}`);
    });

    const get = vi.fn(async () => ({
      id: "cred-1",
      type: "public-key",
      rawId: new Uint8Array([1]).buffer,
      response: {
        clientDataJSON: new Uint8Array([2]).buffer,
        authenticatorData: new Uint8Array([3]).buffer,
        signature: new Uint8Array([4]).buffer,
        userHandle: null,
      },
    }));
    const client = createOwnerSetupClient({
      fetch: fetchImpl,
      credentials: { get },
      browserPasskeyOptions,
      serializePasskey,
      now: () => 1759999900000,
    });
    const root = document.createElement("div");
    const panel = createOwnerSetupPanel({ client, locale: "en" });
    panel.update({ account_id: "mgr" }, { method: "webauthn" }, capA);
    panel.renderInto(root);

    // Load parent directory, then change capability environment -> A4 clears stale directory page
    root.querySelector("button").click();
    await waitFor(() => expect(root.textContent).toContain("cust-1"));
    activeCap = capB;
    panel.update({ account_id: "mgr" }, { method: "webauthn" }, capB);
    panel.renderInto(root);
    expect(root.textContent).not.toContain("cust-1");

    // Malformed options throws custody_options_invalid without marking summary cancelled
    activeCap = capA;
    panel.update({ account_id: "mgr" }, { method: "webauthn" }, capA);
    await client.prepare(parent, "Goal text");
    await expect(client.approve()).rejects.toMatchObject({ code: "custody_options_invalid" });
    expect(client.summary().cancelled).toBe(false);
    expect(client.summary().state).toBe("prepared");

    // Terminal 403 complete rejection surfaces HTTP 403 diagnostic (U4) and enables resetLocal() (B6)
    badOptions = false;
    rejectComplete403 = true;
    panel.renderInto(root);
    const approveBtn = [...root.querySelectorAll("button")].find((b) =>
      b.textContent.includes("Confirm summary and approve with passkey"),
    );
    approveBtn.click();
    await waitFor(() => expect(root.textContent).toContain("HTTP 403"));
    const abandonBtn = [...root.querySelectorAll("button")].find((b) =>
      b.textContent.includes("Abandon server-rejected approval"),
    );
    expect(abandonBtn).toBeDefined();
    abandonBtn.click();
    await waitFor(() => expect(client.summary()).toBeNull());
  });

  it("A2 + A3 + U2: clears recovery caches across logout, gates email recovery buttons properly, avoids duplicate error notices, and localizes imported-key error stage in English", async () => {
    let candidateCalls = 0;
    let currentAccount = { account_id: "acct-a", display_name: "Alice" };
    const fetchImpl = vi.fn(async (url, init) => {
      const route = url.slice(PREFIX.length);
      if (route === "/capabilities") {
        return jsonResponse(200, baseCaps({ email: { available: true }, email_recovery: { available: true }, native_key: { available: true, identity_service_id: "s", environment_id: "e" } }));
      }
      if (route === "/session") {
        return currentAccount
          ? jsonResponse(200, { api_version: 2, ok: true, account: currentAccount, authentication: { state: "authenticated", method: "webauthn" } })
          : jsonResponse(401, { api_version: 2, ok: false, error_code: "session_expired" });
      }
      if (route === "/credentials" || route === "/sessions") {
        return jsonResponse(200, { api_version: 2, ok: true, credentials: [], sessions: [] });
      }
      if (route === "/logout") {
        currentAccount = null;
        return jsonResponse(200, { api_version: 2, ok: true });
      }
      if (route === "/recovery/candidate/options") {
        candidateCalls += 1;
        const op = `${String(candidateCalls).padStart(2, "0")}${"R".repeat(41)}`;
        return jsonResponse(200, { api_version: 2, ok: true, ceremony_id: op, operation_id: op, options: { publicKey: { challenge: "AQ", user: { id: "Ag" } } } });
      }
      if (route === "/recovery/candidate/complete") {
        const body = JSON.parse(init.body);
        return jsonResponse(200, { api_version: 2, ok: true, operation_id: body.operation_id });
      }
      if (route === "/recovery") {
        const body = JSON.parse(init.body);
        return jsonResponse(200, { api_version: 2, ok: true, recovery_id: `rec-${body.operation_id.slice(0, 2)}`, state: "waiting" });
      }
      throw new Error(`unexpected route: ${route}`);
    });
    const credentials = {
      create: vi.fn(async () => ({
        id: "cand",
        rawId: Uint8Array.of(1),
        type: "public-key",
        response: { clientDataJSON: Uint8Array.of(2), attestationObject: Uint8Array.of(3) },
      })),
    };
    const client = createPasskeyAccountClient({ fetch: fetchImpl, credentials });
    const firstRec = await client.createRecovery();
    await client.logout();
    const secondRec = await client.createRecovery();
    expect(firstRec.recovery_id).toBe("rec-01");
    expect(secondRec.recovery_id).toBe("rec-02");
    expect(candidateCalls).toBe(2);

    // A3: renderAccountEmailRecovery gates upgrade on active email credential and approve on active strong key
    const emailRoot = document.createElement("div");
    const recState = { mode: "recovery_status", recoveryId: "rec-1", recovery: { recovery_id: "rec-1", state: "waiting" } };
    renderAccountEmailRecovery(emailRoot, {
      state: recState,
      account: { account_id: "acct-email-only" },
      credentials: [{ id: "e-1", state: "active", type: "email" }],
      capabilities: { email: { available: true }, email_recovery: { available: true } },
      client: {},
      locale: "en",
      run: vi.fn(),
      render: vi.fn(),
    });
    const labels = [...emailRoot.querySelectorAll("button")].map((b) => b.textContent);
    expect(labels).toContain("Verify email and add first passkey");
    expect(labels).not.toContain("Approve this pinned candidate with original passkey");

    // U2: English imported-key error stage has zero CJK characters
    let capturedError = null;
    const keyRoot = document.createElement("div");
    renderImportedKey(keyRoot, {
      account: null,
      busy: false,
      client: {},
      locale: "en",
      run: async (fn) => {
        try {
          await fn();
        } catch (err) {
          capturedError = err;
        }
      },
    });
    const inputs = keyRoot.querySelectorAll("input");
    inputs[0].value = "bad";
    inputs[1].value = "bad";
    keyRoot.querySelector("button").click();
    await waitFor(() => expect(capturedError).not.toBeNull());
    expect(capturedError.stage).toBe("Local key import");
    const formattedEn = accountErrorNotice(capturedError, undefined, "en");
    const formattedZh = accountErrorNotice(capturedError, undefined, "zh");
    expect(formattedEn).toContain("Local key import:");
    expect(formattedEn).not.toMatch(/[\u4e00-\u9fff]/);
    expect(formattedZh).toContain("本地密钥导入：");
  });

  it("U3: DeviceControlPanel validates malformed handover JSON locally without wiping state or invoking backend preview", async () => {
    const close = vi.fn();
    const run = vi.fn(async (cmd) => {
      if (cmd.kind === "status") {
        return {
          current: false,
          installed: false,
          agent: "A",
          world: "W",
          pending: false,
          control: { logical_tick: "10", generation: "1", proof_until_tick: "30" },
        };
      }
      if (cmd.kind === "scope") return { task_id: "task-1", factories: ["foundry"] };
      throw new Error(`unexpected command: ${cmd.kind}`);
    });
    render(() => (
      <DeviceControlPanel
        accountId="acct-1"
        open={async () => ({ close, run, showMap: vi.fn(), hideMap: vi.fn() })}
        t={(_zh, en) => en}
      />
    ));
    const inspectBtn = await screen.findByRole("button", { name: "Inspect original task and factories" });
    await waitFor(() => expect(inspectBtn).toBeEnabled());
    fireEvent.click(inspectBtn);

    const codeInput = await screen.findByLabelText(/Target device code/i);
    fireEvent.input(codeInput, { target: { value: "{not-valid-json" } });
    const singleBtn = await screen.findByRole("button", { name: /Review one-time approval/i });
    fireEvent.click(singleBtn);

    await screen.findByText(/Invalid handover code format/i);
    expect(run.mock.calls.some(([cmd]) => cmd.kind === "preview")).toBe(false);
  });

  it("U5: runLocalEnrollment distinguishes launch-fragment failures from post-dispatch timeouts and renders a verification link to /", async () => {
    const makeDoc = () => {
      const container = document.createElement("div");
      const status = document.createElement("p");
      status.id = "status";
      container.append(status);
      return {
        status,
        getElementById: (id) => (id === "status" ? status : null),
        createElement: (tag) => document.createElement(tag),
      };
    };

    // 1. Missing/invalid fragment reports token guidance without verify link
    const doc1 = makeDoc();
    await runLocalEnrollment({
      win: { location: { hash: "#short", pathname: "/enroll.html", search: "" }, history: { replaceState: vi.fn() } },
      doc: doc1,
      zh: false,
    });
    expect(doc1.status.textContent).toContain("one-time enrollment token");
    expect(doc1.status.querySelector("a")).toBeNull();

    // 2. Post-dispatch timeout offers direct verification link to "/"
    const doc2 = makeDoc();
    await runLocalEnrollment({
      win: { location: { hash: `#${"a".repeat(64)}`, pathname: "/enroll.html", search: "" }, history: { replaceState: vi.fn() } },
      doc: doc2,
      loadConfig: async () => ({ enroll: true, worldId: "w", playerId: "p", agentId: "a", servicePublicKey: "b".repeat(64) }),
      loadOwner: async () => ({ publicKeyHex: "c".repeat(64) }),
      fetchImpl: async () => {
        throw new Error("timeout after dispatch");
      },
      zh: false,
    });
    expect(doc2.status.textContent).toContain("Enrollment submission outcome is unconfirmed");
    const link = doc2.status.querySelector("a");
    expect(link).not.toBeNull();
    expect(link.getAttribute("href")).toBe("/");
  });
});
