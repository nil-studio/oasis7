import { describe, it } from "vitest";
import assert from "node:assert/strict";
import { createPasskeyAccountClient } from "./viewer_passkey_account_module.js";
import { createViewerLocalEntry } from "./viewer_local_entry.js";

const origin = "https://game.example";
const root = "/api/public/hosted-account/v2";
const operation = "S".repeat(43);

function setup() {
  const entries = new Map();
  const storage = {
    async get(key) { return structuredClone(entries.get(key)); },
    async update(key, change) {
      const value = change(structuredClone(entries.get(key)));
      if (value?.phase === server.failAt) throw new Error("disk full");
      entries.set(key, structuredClone(value));
      return structuredClone(value);
    },
  };
  const history = [];
  const server = {
    cookie: false, session: "", receipt: "pending", complete: "ok", enabled: true, failAt: "none",
    current: () => [...entries.values()].find(item => item.phase),
    history, entries, storage,
  };
  const fetch = async (path, init) => {
    assert.equal(init.credentials, "same-origin");
    assert.equal(init.cache, "no-store");
    const route = path.slice(root.length);
    const body = init.body && JSON.parse(init.body);
    if (init.method === "POST") assert.equal(init.headers["X-Oasis7-CSRF"], "csrf");
    history.push({ route, body });
    const json = (payload, status = 200) => new Response(JSON.stringify({
      api_version: 2, ok: status === 200, ...payload,
    }), { status });
    if (route === "/capabilities") {
      server.onCapabilities?.();
      return json({ csrf_token: "csrf", registration_enabled: server.enabled, local_identity: {
        available: true, enrollment_enabled: server.enabled, session_cookie_present: server.cookie,
        protocol_version: 1, algorithm: "Ed25519", namespace: "preview", origins: [origin],
        options_path: root + "/local-identity/options", complete_path: root + "/local-identity/complete",
        ...server.override,
      } });
    }
    if (route === "/session") {
      if (server.sessionFailure) return new Response(JSON.stringify(server.sessionFailure), { status: 401 });
      if (server.sessionError) return json({ error_code: "service_unavailable" }, 503);
      if (!server.session) return json({ error_code: "session_expired" }, 401);
      return json({ authentication: { state: "authenticated" }, account: { account_id: server.session } });
    }
    if (route === "/local-identity/options") {
      await server.onOptions?.();
      return json({ challenge: { ...body, operation_id: server.operation || operation, nonce: "ef".repeat(32),
        origin, namespace: "preview", ...server.invalidChallenge }, expires_at: Date.now() + 120000 });
    }
    if (route === "/local-identity/complete") {
      server.stageAtWrite = structuredClone(server.current());
      server.onComplete?.();
      if (server.rejection) return json({ error_code: server.rejection[1] }, server.rejection[0]);
      if (server.complete === "lost") throw new Error("offline");
      if (server.complete === "conflict") return json({ error_code: "credential_conflict" }, 409);
      if (server.complete === "revoked") return json({ error_code: "authentication_failed" }, 401);
      server.cookie = true;
      server.session = server.switchTo || "player-a";
      return json({ phase: "authenticated", account: { account_id: "player-a" } });
    }
    if (route.startsWith("/operations/")) {
      if (server.lookupFailure) return json({ error_code: server.lookupFailure[1] }, server.lookupFailure[0]);
      if (server.denied) return json({ error_code: "authentication_failed" }, 401);
      return json({ phase: server.receipt, session_matches: server.matches, account_retained: server.receipt === "consumed" });
    }
    throw new Error("unhandled route");
  };
  server.reopen = () => createViewerLocalEntry({
    client: createPasskeyAccountClient({ fetch }), storage, location: { origin },
  });
  server.writes = () => history.filter(row => row.body);
  return server;
}

describe("viewer local entry", () => {
  it("does not create an identity on inspection or resume, and sends proof only after recording its reference", async () => {
    const s = setup();
    assert.equal((await s.reopen().run("inspect")).phase, "new_player");
    assert.equal((await s.reopen().run("resume")).phase, "new_player");
    assert.equal(s.entries.size, 0);
    assert.equal(s.writes().length, 0);
    const result = await s.reopen().run("enroll");
    assert.deepEqual(result, { phase: "account_ready", accountId: "player-a" });
    assert.equal(s.stageAtWrite.phase, "outcome_unknown");
    assert.equal(s.stageAtWrite.operation_id, operation);
    assert.deepEqual(Object.keys(s.stageAtWrite).sort(), ["intent", "operation_id", "phase", "revision"]);
    assert.equal(s.history.at(-1).route, "/session");
    assert.deepEqual(Object.keys(s.writes()[1].body).sort(), ["operation_id", "signature"]);
    assert.equal(s.current().phase, "registered");
    s.enabled = false; s.cookie = false; s.session = "";
    assert.equal((await s.reopen().run("enroll")).phase, "resume_available");
    assert.equal((await s.reopen().run("resume")).phase, "account_ready");
    assert.equal(s.writes()[0].body.public_key, s.writes()[2].body.public_key);
    assert.equal(s.writes()[2].body.intent, "resume");
  });

  it("never starts when the grant, origin, session or cookie state is unsuitable", async () => {
    for (const flags of [{ enabled: false }, { sessionError: true }, { cookie: true },
      { override: { origins: ["https://wrong.example"] } }, { session: "other", cookie: true }]) {
      const s = Object.assign(setup(), flags);
      const result = await s.reopen().run("enroll");
      assert.notEqual(result.phase, "account_ready");
      assert.equal(s.entries.size, 0);
      assert.equal(s.writes().length, 0);
    }
  });

  it("stops before posting if the journal commit fails or signing cannot proceed", async () => {
    for (const flags of [{ failAt: "outcome_unknown" }, { invalidChallenge: { intent: "first_bind" } }]) {
      const s = Object.assign(setup(), flags);
      assert.notEqual((await s.reopen().run("enroll")).phase, "account_ready");
      assert.equal(s.writes().length, 1);
      assert.equal(s.current().phase, "prepared");
      assert.equal(s.current().operation_id, operation);
    }
  });

  it("queries only the original operation after reload, including lost pre-auth context", async () => {
    const s = Object.assign(setup(), { complete: "lost" });
    assert.equal((await s.reopen().run("enroll")).phase, "outcome_unknown");
    for (const denied of [true, false]) {
      s.denied = denied;
      assert.equal((await s.reopen().run("enroll")).phase, "outcome_unknown");
      assert.equal(s.history.at(-1).route, "/operations/" + operation);
    }
    s.receipt = "consumed";
    assert.equal((await s.reopen().run("enroll")).phase, "resume_available");
    assert.equal(s.writes().length, 2);
    assert.equal(s.current().phase, "registered");
  });

  it("only accepts a recovered operation with a matching authenticated session", async () => {
    for (const matches of [undefined, false, true]) {
      const s = Object.assign(setup(), { complete: "lost" });
      await s.reopen().run("enroll");
      Object.assign(s, { session: "player-a", cookie: true, receipt: "consumed", matches });
      const result = await s.reopen().run("inspect");
      assert.equal(result.phase, matches ? "account_ready" : "existing_session");
      assert.equal(s.writes().length, 2);
    }
  });

  it("allows explicit same-key enrollment after an uncommitted expiration, never retrying on inspection", async () => {
    const s = Object.assign(setup(), { complete: "lost" });
    await s.reopen().run("enroll");
    s.receipt = "expired";
    assert.equal((await s.reopen().run("inspect")).phase, "enroll_retry");
    assert.equal(s.writes().length, 2);
    s.complete = "ok";
    assert.equal((await s.reopen().run("enroll")).phase, "account_ready");
    assert.equal(s.writes()[0].body.public_key, s.writes()[2].body.public_key);
  });

  it("does not take over another account or silently recreate an identity after a conflict", async () => {
    const s = Object.assign(setup(), { complete: "conflict" });
    assert.equal((await s.reopen().run("enroll")).phase, "resume_available");
    assert.equal((await s.reopen().run("enroll")).phase, "resume_available");
    s.complete = "revoked";
    assert.notEqual((await s.reopen().run("resume")).phase, "account_ready");
    assert.notEqual((await s.reopen().run("enroll")).phase, "account_ready");
    assert.deepEqual(s.writes().filter(row => row.body.intent).map(row => row.body.intent), ["enroll", "resume"]);
    const other = Object.assign(setup(), { switchTo: "other" });
    assert.equal((await other.reopen().run("enroll")).phase, "existing_session");
  });

  it("fences stale work during options, final CSRF lookup and complete", async () => {
    for (const step of ["options", "preflight", "complete"]) {
      const s = setup(), entry = s.reopen();
      if (step === "options") s.onOptions = () => entry.invalidate();
      if (step === "preflight") s.onCapabilities = () => {
        if (s.current()?.phase === "outcome_unknown") entry.invalidate();
      };
      if (step === "complete") s.onComplete = () => entry.invalidate();
      assert.equal((await entry.run("enroll")).phase, "stale");
      assert.equal(s.writes().length, step === "complete" ? 2 : 1);
      assert.notEqual(s.current()?.phase, "registered");
    }
  });

  it("distinguishes a failed preflight from an ambiguous complete", async () => {
    const s = setup();
    s.onCapabilities = () => {
      if (s.current()?.phase === "outcome_unknown") s.override = { namespace: "changed" };
    };
    assert.equal((await s.reopen().run("enroll")).phase, "local_identity_changed");
    assert.equal(s.writes().length, 1);
    assert.equal(s.current().phase, "prepared");
    s.onCapabilities = undefined;
    s.override = undefined;
    assert.equal((await s.reopen().run("inspect")).phase, "enroll_retry");
    assert.equal((await s.reopen().run("enroll")).phase, "account_ready");
    assert.equal(s.writes()[0].body.public_key, s.writes()[1].body.public_key);
  });

  it("rejects the late tab if another tab has committed the same journal revision", async () => {
    const s = setup();
    let release;
    const gate = new Promise(resolve => { release = resolve; });
    s.onOptions = () => {
      if (s.writes().length === 2) release();
      return gate;
    };
    const runs = await Promise.all([s.reopen().run("enroll"), s.reopen().run("enroll")]);
    assert.deepEqual(runs.map(r => r.phase).sort(), ["account_ready", "local_identity_changed"]);
    assert.equal(s.writes().filter(r => r.route.endsWith("/complete")).length, 1);
    assert.equal(s.writes()[0].body.public_key, s.writes()[1].body.public_key);
  });

  it("offers only explicit same-key resume when the original pre-auth cookie expires", async () => {
    const s = Object.assign(setup(), { complete: "lost" });
    await s.reopen().run("enroll");
    const original = structuredClone(s.current());
    Object.assign(s, { denied: true, operation: "R".repeat(43), complete: "ok", enabled: false });
    const inspect = await s.reopen().run("inspect");
    assert.equal(inspect.nextAction, "resume");
    assert.equal(inspect.phase, "outcome_unknown");
    assert.equal((await s.reopen().run("enroll")).phase, "outcome_unknown");
    assert.deepEqual(s.current(), original);
    assert.equal(s.writes().length, 2);
    assert.equal((await s.reopen().run("resume")).phase, "account_ready");
    assert.equal(s.stageAtWrite.original_operation_id, operation);
    assert.equal(s.stageAtWrite.operation_id, s.operation);
    assert.equal(s.current().phase, "registered");
    assert.equal(s.current().original_operation_id, undefined);
    assert.equal(s.writes()[0].body.public_key, s.writes()[2].body.public_key);
    assert.equal(s.writes()[2].body.intent, "resume");
    assert.equal(s.history.at(-1).route, "/session");
  });

  it("retains the first unknown reference through a failed resume without making a replacement", async () => {
    const s = Object.assign(setup(), { complete: "lost" });
    await s.reopen().run("enroll");
    Object.assign(s, { operation: "A".repeat(43), denied: true });
    assert.equal((await s.reopen().run("resume")).phase, "outcome_unknown");
    assert.equal(s.current().original_operation_id, operation);
    assert.equal(s.current().operation_id, s.operation);
    Object.assign(s, { operation: "B".repeat(43), complete: "revoked" });
    assert.equal((await s.reopen().run("resume")).phase, "authentication_failed");
    assert.deepEqual(s.history.filter(row => row.route.startsWith("/operations/")).map(row => row.route), [
      "/operations/" + operation, "/operations/" + "A".repeat(43),
    ]);
    assert.equal(s.current().original_operation_id, operation);
    assert.equal(s.current().operation_id, s.operation);
    assert.equal((await s.reopen().run("enroll")).phase, "resume_available");
    assert.deepEqual(s.writes().filter(r => r.body.intent).map(r => r.body.intent), ["enroll", "resume", "resume"]);
  });

  it("keeps unknown outcomes query-only for pending, generic failure, unavailable and existing sessions", async () => {
    for (const flags of [{}, { lookupFailure: [503, "identity_store_unavailable"] },
      { lookupFailure: [401, "session_expired"] }, { lookupFailure: [429, "rate_limited"] },
      { denied: true, cookie: true }, { denied: true, cookie: true, session: "other" }]) {
      const s = Object.assign(setup(), { complete: "lost" });
      await s.reopen().run("enroll");
      Object.assign(s, flags);
      const before = structuredClone(s.current());
      assert.notEqual((await s.reopen().run("resume")).phase, "account_ready");
      assert.deepEqual(s.current(), before);
      assert.equal(s.writes().length, 2);
    }
  });

  it("separates authoritative rejections from an ambiguous transport failure", async () => {
    for (const [status, code] of [[403, "registration_closed"], [403, "csrf_failed"], [403, "origin_rejected"],
      [429, "rate_limited"], [410, "ceremony_expired"], [401, "session_expired"], [401, "authentication_failed"]]) {
      const s = Object.assign(setup(), { rejection: [status, code] });
      assert.equal((await s.reopen().run("enroll")).phase, code);
      assert.equal(s.current().phase, "retry");
      assert.equal(s.current().intent, code === "authentication_failed" ? "resume" : "enroll");
      assert.equal(s.writes().length, 2);
    }
    for (const rejection of [[503, "rate_limited"], [202, "operation_pending"], [503, "identity_store_unavailable"]]) {
      const s = Object.assign(setup(), { rejection });
      assert.equal((await s.reopen().run("enroll")).phase, "outcome_unknown");
      assert.equal(s.current().phase, "outcome_unknown");
    }
  });

  it("rolls back only the exact unsent revision when invalidated during the last CSRF refresh", async () => {
    for (const changed of ["none", "revision", "operation_id"]) {
      const s = setup(), entry = s.reopen();
      s.onCapabilities = () => {
        const state = s.current();
        if (state?.phase !== "outcome_unknown") return;
        if (changed === "revision") state.revision += 1;
        if (changed === "operation_id") state.operation_id = "T".repeat(43);
        entry.invalidate();
      };
      assert.equal((await entry.run("enroll")).phase, "stale");
      assert.equal(s.writes().length, 1);
      assert.equal(s.current().phase, changed === "none" ? "prepared" : "outcome_unknown");
      if (changed === "none") {
        s.onCapabilities = undefined;
        assert.equal((await s.reopen().run("inspect")).phase, "enroll_retry");
        assert.equal((await s.reopen().run("enroll")).phase, "account_ready");
      }
    }
  });

  it("requires an explicit v2 session rejection before starting a local identity", async () => {
    for (const sessionFailure of [
      { error_code: "session_expired" },
      { api_version: 1, ok: false, error_code: "session_expired" },
      { api_version: 2, error_code: "session_expired" },
      { api_version: 2, ok: true, error_code: "session_expired" },
      { api_version: 2, ok: false, error_code: "authentication_failed" },
    ]) {
      const s = Object.assign(setup(), { sessionFailure });
      assert.equal((await s.reopen().run("enroll")).phase, "entry_unavailable");
      assert.equal(s.entries.size, 0);
      assert.equal(s.writes().length, 0);
    }
  });
});
