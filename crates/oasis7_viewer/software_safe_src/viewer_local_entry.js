// Unwired consumer for #10340. A verified account still needs a separate, explicit world admission.
import { createBrowserGameDatabase, gameStorageFail } from "./browser_game_identity.js";
import { createBrowserLocalIdentity } from "./browser_local_identity.js";

const api = "/api/public/hosted-account/v2/local-identity/";
const outcome = phase => ({ phase });
const account = accountId => ({ phase: "account_ready", accountId });
const operationId = id => typeof id === "string" && /^[A-Za-z0-9_-]{16,128}$/.test(id);

// Recovery refers to canonical 32-byte server identifiers. The last symbol has two zero padding bits.
const recoveryId = id => typeof id === "string" && /^[A-Za-z0-9_-]{42}[AEIMQUYcgkosw048]$/.test(id);
const retryPhase = "enrollment_retry_available";

function matchesRetryReceipt(reply, state) {
  return state?.phase === "outcome_unknown" && state.intent === "resume" && state.enrollment_recovery === true
    && state.original_intent === "enroll" && reply?.api_version === 2 && reply.ok === true
    && reply.phase === retryPhase && reply.account_retained === false && Object.keys(reply).length === 6
    && reply.operation_id === state.operation_id && reply.enrollment_operation_id === state.original_operation_id;
}

// Interpret only explicit v2 refusals. A transport error or an unrecognized response
// cannot release the journal, even if its HTTP status resembles one of these.
const refusals = {
  401: ["authentication_failed", "session_expired"],
  403: ["csrf_failed", "origin_rejected", "registration_closed"],
  409: ["credential_conflict", "already_authenticated"],
  410: ["ceremony_expired"],
  429: ["rate_limited"],
};
function refusal(error) {
  const body = error.payload;
  return body?.api_version === 2 && body.ok === false && refusals[error.status]?.includes(body.error_code)
    ? body.error_code : null;
}

export function localCapabilities(reply, origin) {
  const c = reply?.local_identity;
  if (reply?.api_version !== 2 || reply.ok !== true || !reply.csrf_token
    || c?.available !== true || c.protocol_version !== 1 || c.algorithm !== "Ed25519"
    || !Array.isArray(c.origins) || !c.origins.includes(origin)
    || c.options_path !== api + "options" || c.complete_path !== api + "complete"
    || typeof c.session_cookie_present !== "boolean" || typeof c.enrollment_enabled !== "boolean"
    || typeof c.namespace !== "string" || !/^[A-Za-z0-9_.:-]{1,128}$/.test(c.namespace)) {
    gameStorageFail("local_identity_unavailable");
  }
  return c;
}

async function sessionAccount(client, cookiePresent) {
  try {
    const r = await client.session();
    const id = r?.account?.account_id;
    if (r?.api_version !== 2 || r.ok !== true || r.authentication?.state !== "authenticated"
      || typeof id !== "string" || !id) gameStorageFail("account_response_invalid");
    return id;
  } catch (error) {
    if (error.status !== 401) throw error;
    if (refusal(error) !== "session_expired") gameStorageFail("account_response_invalid");
    if (cookiePresent) gameStorageFail("session_expired");
    return null;
  }
}

// A stale reader must not overwrite another tab's latest operation.
async function journal(db, scope, assertCurrent) {
  let state = await db.get(scope);
  if (state !== undefined && (!Number.isSafeInteger(state?.revision) || state.revision < 1
    || !["enroll", "resume"].includes(state.intent)
    || !["prepared", "outcome_unknown", "registered", "retry"].includes(state.phase)
    || (state.original_operation_id !== undefined && (state.phase === "registered" || state.intent !== "resume" || !operationId(state.original_operation_id)))
    || (state.original_intent !== undefined && (!state.original_operation_id || !["enroll", "resume"].includes(state.original_intent)))
    || (state.enrollment_recovery !== undefined && (state.enrollment_recovery !== true || state.original_intent !== "enroll"
      || !recoveryId(state.operation_id) || !recoveryId(state.original_operation_id) || state.operation_id === state.original_operation_id))
    || !operationId(state.operation_id))) gameStorageFail("local_identity_corrupt");
  return {
    read: () => state,
    // A stale generation cannot act on the UI. It may undo only its own unsent write.
    async undoUnsent(operation_id, revision) {
      await db.update(scope, current => {
        if (current?.phase !== "outcome_unknown" || current.operation_id !== operation_id
          || current.revision !== revision) gameStorageFail("local_identity_changed");
        return { ...current, phase: "prepared", revision: revision + 1 };
      });
    },
    async save(phase, intent, operation_id, original = state) {
      assertCurrent();
      const next = { phase, intent, operation_id, revision: (state?.revision ?? 0) + 1 };
      if (intent === "resume" && phase !== "registered" && original?.original_operation_id) {
        next.original_operation_id = original.original_operation_id;
        // An older journal can contain a reference from an ordinary resume. Never infer enrollment.
        if (original.original_intent) next.original_intent = original.original_intent;
        if (original.enrollment_recovery) next.enrollment_recovery = true;
      }
      await db.update(scope, current => {
        assertCurrent();
        if (current?.revision !== state?.revision || current?.operation_id !== state?.operation_id
          || current?.phase !== state?.phase || current?.intent !== state?.intent
          || current?.original_intent !== state?.original_intent || current?.original_operation_id !== state?.original_operation_id
          || current?.enrollment_recovery !== state?.enrollment_recovery) gameStorageFail("local_identity_changed");
        return next;
      });
      assertCurrent();
      const saved = await db.get(scope);
      if (Object.keys(next).some(k => saved?.[k] !== next[k])) gameStorageFail("local_identity_commit_failed");
      state = next;
      assertCurrent();
    },
  };
}

export function createViewerLocalEntry({ client, location = globalThis.location, storage, indexedDB }) {
  const db = storage ?? createBrowserGameDatabase(indexedDB, { strict: true });
  let generation = 0;
  let retryScope;
  let resetCandidate;
  async function run(action) {
    if (!["inspect", "enroll", "resume", "reset_local", "reset_retired_local", "clear_stale_session"].includes(action)) return outcome("invalid_action");
    const active = ++generation;
    const assertCurrent = () => { if (active !== generation) gameStorageFail("stale"); };
    try {
      const result = await execute(action, assertCurrent);
      assertCurrent();
      if (result.phase === "new_player") retryScope = undefined;
      return result;
    } catch (error) {
      if (active !== generation) return outcome("stale");
      const known = ["local_identity_unavailable", "local_identity_corrupt", "local_identity_changed",
        "local_identity_challenge_invalid", "identity_scope_invalid", "session_expired", "registration_closed",
        "authentication_failed", "local_identity_retired",
        "local_identity_commit_failed", "indexeddb_unavailable", "indexeddb_strict_unavailable",
        "indexeddb_transaction_failed", "webcrypto_unavailable", "local_identity_storage_unavailable"];
      return outcome(known.includes(error.code) ? error.code : "entry_unavailable");
    }
  }

  async function execute(action, assertCurrent) {
    const origin = location.origin;
    const advertised = await client.capabilities();
    const c = localCapabilities(advertised, origin);
    if (action === "clear_stale_session") {
      assertCurrent();
      const active = await sessionAccount(client, false);
      assertCurrent();
      if (active) return outcome("existing_session");
      if (c.session_cookie_present) {
        const pinned = typeof advertised.csrf_token === "string" && advertised.csrf_token ? advertised.csrf_token : undefined;
        try {
          await client.logout(pinned ? { expectedCsrf: pinned } : {});
        } catch (error) {
          if (refusal(error) !== "csrf_failed" && refusal(error) !== "state_changed") throw error;
          assertCurrent();
          if (await sessionAccount(client, false)) return outcome("existing_session");
        }
        assertCurrent();
      }
      return execute("inspect", assertCurrent);
    }
    const session = await sessionAccount(client, c.session_cookie_present);
    assertCurrent();
    const store = createBrowserLocalIdentity({ namespace: c.namespace, location, storage: db });
    if (action === "reset_local" || action === "reset_retired_local") {
      if (session) return outcome("existing_session");
      if (action === "reset_retired_local") {
        const retiredKey = await store.getRetiredPublicKey();
        if (!retiredKey) gameStorageFail("local_identity_changed");
        assertCurrent();
        await store.resetRetiredIdentity(retiredKey);
      } else {
        const expectedKey = resetCandidate?.origin === origin && resetCandidate?.namespace === c.namespace
          ? resetCandidate.publicKeyHex
          : (await store.getExisting()).publicKeyHex;
        assertCurrent();
        await store.resetIdentity(expectedKey);
      }
      assertCurrent();
      resetCandidate = undefined;
      retryScope = undefined;
      return outcome(c.enrollment_enabled ? "new_player" : "registration_closed");
    }
    let identity;
    try { identity = await store.getExisting(); }
    catch (error) {
      resetCandidate = undefined;
      if (session) return outcome("existing_session");
      if (error.code === "local_identity_retired") return { phase: "local_identity_retired", nextAction: "passkey_login" };
      if (error.code !== "identity_missing") throw error;
      if (action !== "enroll") return outcome("new_player");
      if (retryScope) gameStorageFail("local_identity_changed");
      if (!c.enrollment_enabled) return outcome("registration_closed");
      assertCurrent();
      identity = await store.getOrCreate();
    }
    resetCandidate = { origin, namespace: c.namespace, publicKeyHex: identity.publicKeyHex };
    const key = "local-entry-v1:" + JSON.stringify([origin, c.namespace, identity.publicKeyHex]);
    // A visible retry must never silently become a fresh registration after storage or deployment changes.
    if (action === "enroll" && retryScope && key !== retryScope) gameStorageFail("local_identity_changed");
    const offerRetry = enabled => {
      assertCurrent();
      retryScope = key;
      return outcome(enabled ? "enroll_retry" : "registration_closed");
    };
    const log = await journal(db, key, assertCurrent);
    assertCurrent();
    const state = log.read();
    async function verifyRetry(reply) {
      const record = log.read();
      if (session) return outcome("existing_session");
      if (!matchesRetryReceipt(reply, record) || c.enrollment_recovery !== true) return outcome("outcome_unknown");
      const fresh = localCapabilities(await client.capabilities(), origin);
      assertCurrent();
      if (fresh.namespace !== c.namespace || fresh.enrollment_recovery !== true) return outcome("outcome_unknown");
      if (fresh.session_cookie_present || await sessionAccount(client, false)) return outcome("existing_session");
      const current = await store.getExisting();
      if (location.origin !== origin || current.publicKeyHex !== identity.publicKeyHex) gameStorageFail("local_identity_changed");
      // The server has fenced older writes. Authorize a future click, not another POST in this run.
      await log.save("retry", "enroll", record.original_operation_id);
      return offerRetry(fresh.enrollment_enabled);
    }
    let original = state?.original_operation_id;
    let originalIntent = state?.original_intent;
    if (state?.phase === "outcome_unknown") {
      let receipt, freshResume = false;
      try { receipt = await client.operation(state.operation_id); }
      catch (error) {
        assertCurrent();
        if (session) return outcome("existing_session");
        if (c.session_cookie_present || refusal(error) !== "authentication_failed") return outcome("outcome_unknown");
        // Loss of the pre-auth cookie says nothing about whether enrollment committed.
        // Only an explicit, fresh same-key login can prove access. Never re-enroll here.
        if (action !== "resume") return { phase: "outcome_unknown", nextAction: "resume" };
        if (!original) {
          original = state.operation_id;
          originalIntent = state.intent;
        }
        freshResume = true;
      }
      assertCurrent();
      if (!freshResume) {
        if (receipt?.api_version !== 2 || receipt.ok !== true) return outcome("outcome_unknown");
        if (receipt.phase === retryPhase) return verifyRetry(receipt);
        if (receipt.phase === "consumed" && receipt.account_retained === true) {
          await log.save("registered", state.intent, state.operation_id);
          if (!session) return outcome("resume_available");
          if (receipt.session_matches !== true) return outcome("existing_session");
          const current = await sessionAccount(client, true);
          return session === current ? account(current) : outcome("existing_session");
        }
        if (!["expired", "cancelled", "exhausted"].includes(receipt.phase)) {
          return outcome(session ? "existing_session" : "outcome_unknown");
        }
        await log.save("retry", state.intent, state.operation_id);
        if (session) return outcome("existing_session");
        return state.intent === "enroll" ? offerRetry(c.enrollment_enabled) : outcome("resume_available");
      }
    }
    if (session) return outcome("existing_session");
    const expected = original || state?.phase === "registered" || state?.intent === "resume" ? "resume" : "enroll";
    if (expected === "enroll" && !c.enrollment_enabled) return outcome("registration_closed");
    if (action !== expected) return expected === "resume" ? outcome("resume_available") : offerRetry(c.enrollment_enabled);
    const recover = action === "resume" && originalIntent === "enroll" && recoveryId(original) && c.enrollment_recovery === true;
    // This guard also runs after the account client's CSRF refresh and immediately before each POST.
    const guard = fresh => {
      assertCurrent();
      const now = localCapabilities(fresh, origin);
      if (now.namespace !== c.namespace || now.session_cookie_present || location.origin !== origin) {
        gameStorageFail("local_identity_changed");
      }
      if (recover && now.enrollment_recovery !== true) gameStorageFail("local_identity_changed");
      if (action === "enroll" && !now.enrollment_enabled) gameStorageFail("registration_closed");
    };
    const request = { intent: action, public_key: identity.publicKeyHex };
    if (recover) request.enrollment_operation_id = original;
    const options = await client.localOptions(request, guard);
    assertCurrent();
    const op = options?.challenge?.operation_id;
    if (!operationId(op) || (recover && (!recoveryId(op) || op === original)) || options?.api_version !== 2 || options.ok !== true
      || !Number.isSafeInteger(options.expires_at) || options.expires_at <= Date.now()) {
      gameStorageFail("local_identity_challenge_invalid");
    }
    await log.save("prepared", action, op, {
      original_operation_id: original, original_intent: originalIntent, enrollment_recovery: recover,
    });
    const proof = await identity.signChallenge(action, options.challenge);
    const writeRevision = log.read().revision + 1;
    let result;
    let dispatched = false;
    try {
      await log.save("outcome_unknown", action, op);
      result = await client.localComplete(proof, fresh => {
        guard(fresh);
        if (Date.now() >= options.expires_at) gameStorageFail("local_identity_challenge_invalid");
        dispatched = true;
      });
    } catch (error) {
      if (!dispatched) {
        await log.undoUnsent(op, writeRevision);
        throw error;
      }
      assertCurrent();
      const code = refusal(error);
      if (!code) return outcome("outcome_unknown");
      // A credential conflict or a failed proof cannot establish absence of an account.
      const resumeOnly = code === "credential_conflict" || code === "authentication_failed";
      const interrupted = action === "enroll" && code === "authentication_failed"
        ? { original_operation_id: op, original_intent: "enroll" } : undefined;
      await log.save("retry", resumeOnly ? "resume" : action, op, interrupted);
      if (code === "credential_conflict" || code === "already_authenticated") {
        const current = await sessionAccount(client, false);
        return outcome(current ? "existing_session" : resumeOnly ? "resume_available" : code);
      }
      return outcome(code);
    }
    assertCurrent();
    if (result?.phase === retryPhase) return verifyRetry(result);
    const expectedId = result?.account?.account_id;
    if (result?.api_version !== 2 || result.ok !== true || result.phase !== "authenticated"
      || typeof expectedId !== "string" || !expectedId) return outcome("outcome_unknown");
    const current = await sessionAccount(client, false);
    assertCurrent();
    await log.save("registered", action, op);
    if (!current) return outcome("resume_available");
    return current === expectedId ? account(current) : outcome("existing_session");
  }
  return { run, invalidate() { generation++; }, close() { generation++; db.close?.(); } };
}
