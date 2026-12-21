const API = "/v1/agent-client";
const IDENTITY = "/api/public/hosted-account/v2/capabilities";
const CODES = new Set([
  "authentication_required", "authentication_failed", "session_expired", "deployment_unavailable",
  "budget_exhausted", "rate_limited", "model_unavailable", "game_executor_unavailable",
  "version_conflict", "list_changed", "connection_capacity_exceeded", "legacy_execution_disabled",
  "invalid_request", "transport_failed", "request_failed",
]);
export class ModelConnectionError extends Error {
  constructor(code, status = 0, operationState = null) { super(CODES.has(code) ? code : "request_failed"); this.code = this.message; this.status = status; this.operationState = ["pending", "ready", "failed", "not_started"].includes(operationState) ? operationState : null; }
}
const text = (value, max = 256) => typeof value === "string" && value.length <= max ? value : "";
const number = (value) => Number.isSafeInteger(value) && value >= 0 ? value : null;
// During deployment drain the browser guard still needs the old worker's phase.
// Never retain its outcome, model diagnostics, or response fields.
function executionEvidence(value) {
  if (value == null) return null;
  if (typeof value !== "object" || Array.isArray(value)
    || !["running", "finished", "stopped"].includes(value.phase)) return { phase: "unknown" };
  return { phase: value.phase };
}
const CONNECTION_STATES = ["checking", "ready", "blocked", "revoked", "expired"];
// A worker reported by either source is still active. The panel and the
// browser admission check must agree even when the session list is stale.
export function hostedRunState(item) {
  if (item?.run_state === "running" || item?.execution?.phase === "running") return "running";
  if (!["stopped", "idle", "unavailable"].includes(item?.run_state)
    || !CONNECTION_STATES.includes(item.state)
    || (item.execution != null && !["finished", "stopped"].includes(item.execution.phase))) return "unknown";
  return item.run_state;
}
export function modelConnectionSnapshot(value) {
  if (!value || !/^[a-zA-Z0-9_-]{1,128}$/.test(value.id || "") || !Number.isSafeInteger(value.version) || value.version < 1) throw new ModelConnectionError("request_failed");
  return { execution: executionEvidence(value.execution), id: value.id, version: value.version, preset_id: text(value.preset_id), state: CONNECTION_STATES.includes(value.state) ? value.state : "unknown", run_state: ["running", "stopped", "idle", "unavailable"].includes(value.run_state) ? value.run_state : "unknown", expires_at_ms: number(value.expires_at_ms), absolute_expires_at_ms: number(value.absolute_expires_at_ms), calls_spent: number(value.calls_spent), tokens_reserved: number(value.tokens_reserved), error_code: CODES.has(value.error_code) ? value.error_code : value.error_code ? "request_failed" : "" };
}
// Only an explicit negative response may hide old controls or skip the
// session inventory. An absent endpoint or a conflicting policy cannot.
export function hostedExecutionDisabled(cap) {
  return cap?.ok === true && cap.enabled === false && cap.authenticated === false
    && cap.reason === "deployment_unavailable" && cap.legacy_execution_policy == null
    && (cap.executor_available === undefined || cap.executor_available === false);
}
export function createViewerModelConnectionClient({ fetch: fetchImpl = globalThis.fetch, operationId = () => globalThis.crypto.randomUUID() } = {}) {
  const pending = new Map();
  async function request(path, body, { method = body === undefined ? "GET" : "POST", identity = false, signal } = {}) {
    let csrf;
    if (body !== undefined) {
      const capabilities = await request(IDENTITY, undefined, { identity: true });
      csrf = text(capabilities.csrf_token, 4096);
      if (!csrf) throw new ModelConnectionError("authentication_required");
    }
    if (signal?.aborted) throw new ModelConnectionError("transport_failed");
    let response;
    try {
      response = await fetchImpl(identity ? path : API + path, { method, signal, credentials: "same-origin", mode: "same-origin", cache: "no-store", redirect: "error", referrerPolicy: "no-referrer", headers: { Accept: "application/json", ...(body === undefined ? {} : { "Content-Type": "application/json", "X-Oasis7-CSRF": csrf }) }, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
    } catch { throw new ModelConnectionError("transport_failed"); }
    let value;
    try { value = await response.json(); } catch { throw new ModelConnectionError("request_failed", response.status); }
    if (signal?.aborted) throw new ModelConnectionError("transport_failed");
    if (!response.ok || value?.ok === false) throw new ModelConnectionError(CODES.has(value?.error_code) ? value.error_code : response.status === 401 ? "authentication_required" : "request_failed", response.status, value?.operation_state);
    return value;
  }
  const path = (connection) => {
    if (!/^[a-zA-Z0-9_-]{1,128}$/.test(connection?.id || "") || !Number.isSafeInteger(connection.version) || connection.version < 1) throw new ModelConnectionError("invalid_request");
    return `/model-connections/${encodeURIComponent(connection.id)}`;
  };
  async function mutate(connection, stop) {
    const key = connection.id;
    const base = path(connection);
    if (stop && !pending.has(key)) pending.set(key, { id: operationId(), version: connection.version });
    const operation = stop ? pending.get(key) : null;
    const complete = () => { if (pending.get(key) === operation) pending.delete(key); };
    try {
      const value = stop
        ? await request(`${base}/stop`, { expected_version: operation.version, operation_id: operation.id })
        : await request(base, { expected_version: connection.version }, { method: "DELETE" });
      const result = modelConnectionSnapshot(value.connection);
      if (value.operation_state !== "pending") complete();
      return result;
    } catch (failure) {
      // HTTP status alone does not prove that the original operation ended.
      if (["ready", "failed", "not_started"].includes(failure.operationState)) complete();
      throw failure;
    }
  }
  return {
    async capabilities({ signal } = {}) {
      const value = await request("/capabilities", undefined, { signal });
      return {
        ok: value.ok === true,
        enabled: typeof value.enabled === "boolean" ? value.enabled : null,
        authenticated: typeof value.authenticated === "boolean" ? value.authenticated : null,
        executor_available: !Object.hasOwn(value, "executor_available") ? undefined
          : typeof value.executor_available === "boolean" ? value.executor_available : "unknown",
        legacy_execution_policy: !Object.hasOwn(value, "legacy_execution_policy") ? null
          : ["management_only", "session_execution"].includes(value.legacy_execution_policy) ? value.legacy_execution_policy : "unknown",
        reason: CODES.has(value.reason) ? value.reason : value.reason ? "request_failed" : "",
        presets: Array.isArray(value.presets) ? value.presets.slice(0, 64)
          .filter((preset) => preset && /^[a-zA-Z0-9_.:-]{1,128}$/.test(preset.id || "") && ["deepseek", "openrouter"].includes(preset.provider_id))
          .map((preset) => ({ id: preset.id, model_id: text(preset.model_id) })) : [],
      };
    },
    async read(connection) { const value = await request(path(connection)); return modelConnectionSnapshot(value.connection); },
    async list({ signal } = {}) {
      const items = [], ids = new Set(), cursors = new Set();
      let cursor = null, cut;
      do {
        const value = await request(cursor ? `/model-connections/pages/${encodeURIComponent(cursor)}` : "/model-connections", undefined, { signal });
        if (value.page_limit !== 64 || !Array.isArray(value.connections) || value.connections.length > 64 || !text(value.list_cut, 128) || (cut && cut !== value.list_cut) || !(value.next_cursor === null || /^[a-zA-Z0-9_-]{1,256}$/.test(value.next_cursor || ""))) throw new ModelConnectionError("request_failed");
        cut = value.list_cut;
        for (const raw of value.connections) {
          const connection = modelConnectionSnapshot(raw);
          if (ids.has(connection.id) || items.length >= 4096) throw new ModelConnectionError("request_failed");
          ids.add(connection.id); items.push(connection);
        }
        cursor = value.next_cursor;
        if (cursor && (cursors.has(cursor) || value.connections.length === 0)) throw new ModelConnectionError("request_failed");
        cursors.add(cursor);
      } while (cursor);
      return items;
    },
    stop(connection) { return mutate(connection, true); },
    forget(connection) { return mutate(connection, false); },
  };
}
