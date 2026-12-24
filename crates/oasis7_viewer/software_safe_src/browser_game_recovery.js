import { browserIdentityScope, createBrowserGameDatabase, gameStorageFail } from "./browser_game_identity.js";
import { validateBrowserActionSelection } from "./browser_game_permit.js";
import { BROWSER_GAME_RUN_LIMITS } from "./browser_model_limits.js";
export { BROWSER_GAME_RUN_LIMITS } from "./browser_model_limits.js";

// Sorting is for local immutable-record comparison only, never wire signatures.
function stable(value) {
  if (value === null || typeof value === "string" || typeof value === "boolean") return value;
  if (typeof value === "number" && Number.isSafeInteger(value)) return value;
  if (Array.isArray(value)) return value.map(stable);
  if (value && Object.getPrototypeOf(value) === Object.prototype) {
    return Object.fromEntries(Object.keys(value).sort().map((key) => {
      if (/^(api_?key|model_?key|authorization|private_?key|credential)$/i.test(key)) gameStorageFail("recovery_secret_forbidden");
      return [key, stable(value[key])];
    }));
  }
  gameStorageFail("recovery_record_invalid");
}
const encode = (value) => JSON.stringify(stable(value));
const copy = (value) => JSON.parse(JSON.stringify(value));
const states = new Set(["received", "pending", "unknown", "history_unavailable", "committed", "rejected", "expired"]);
const terminal = (state) => ["committed", "rejected", "expired"].includes(state);
const integer = (value) => Number.isSafeInteger(value) && value >= 0;
function operationId(value) {
  if (typeof value !== "string" || !value.trim() || value.length > 256) gameStorageFail("recovery_operation_invalid");
  return value;
}

export function createBrowserGameRecovery({ scope, indexedDB, storage,
  locks = globalThis.navigator?.locks, now = Date.now } = {}) {
  const identity = browserIdentityScope(scope);
  if (typeof scope.taskId !== "string" || !scope.taskId.trim() || scope.taskId.length > 512
    || !scope.fence || typeof scope.fence !== "object" || Array.isArray(scope.fence)) {
    gameStorageFail("recovery_scope_invalid");
  }
  const scopeKey = encode({ identity, taskId: scope.taskId });
  const capturedScope = copy(stable(scope));
  const fenceKey = encode(capturedScope);
  const key = `recovery:${scopeKey}`;
  const database = storage ?? createBrowserGameDatabase(indexedDB);
  const initial = () => ({ schema: 1, scopeKey, operations: [], runBudgets: [], actionPermits: [] });
  function validate(record) {
    if (record === undefined) return initial();
    if (record?.schema !== 1 || record.scopeKey !== scopeKey || !Array.isArray(record.operations)
      || record.operations.length > 256) gameStorageFail("recovery_corrupt");
    const ids = new Set();
    for (const entry of record.operations) {
      validateOriginal(entry.original);
      if (browserIdentityScope(entry.scope) !== identity || entry.scope.taskId !== scope.taskId
        || !entry.scope.fence) gameStorageFail("recovery_corrupt");
      if (!states.has(entry.state) || ids.has(entry.original.operationId)) gameStorageFail("recovery_corrupt");
      ids.add(entry.original.operationId);
      if (entry.state === "committed" && !entry.receipt) gameStorageFail("recovery_corrupt");
    }
    // The additive budget field preserves existing originals. An old envelope
    // with no budgets has never authorized a model call through this path.
    if (record.runBudgets === undefined) record.runBudgets = [];
    if (!Array.isArray(record.runBudgets) || record.runBudgets.length > 256) gameStorageFail("run_budget_corrupt");
    const runs = new Set(); const fences = new Set();
    for (const budget of record.runBudgets) {
      operationId(budget.runId);
      if (runs.has(budget.runId) || typeof budget.fenceKey !== "string" || fences.has(budget.fenceKey)
        || !integer(budget.startedAt) || !integer(budget.deadline)
        || budget.deadline - budget.startedAt !== BROWSER_GAME_RUN_LIMITS.maxDurationMs
        || !integer(budget.callsReserved) || budget.callsReserved > BROWSER_GAME_RUN_LIMITS.maxCalls
        || !integer(budget.tokensReserved) || budget.tokensReserved > BROWSER_GAME_RUN_LIMITS.maxTokens
        || !integer(budget.deviceBytesReserved ?? 0) || (budget.deviceBytesReserved ?? 0) > BROWSER_GAME_RUN_LIMITS.maxDeviceBytes
        || !Array.isArray(budget.reservations) || budget.reservations.length !== budget.callsReserved
        || budget.reservations.some((r, index) => r.id !== index + 1 || !integer(r.inputBytes)
          || !integer(r.maxOutputTokens) || r.maxOutputTokens > BROWSER_GAME_RUN_LIMITS.maxOutputTokens
          || !integer(r.tokens) || r.tokens > r.inputBytes + r.maxOutputTokens
          || typeof r.settled !== "boolean"
          || (r.source === "device" ? !integer(r.localOutputBytes) || r.localOutputBytes < 1
            || r.localOutputBytes > BROWSER_GAME_RUN_LIMITS.maxDeviceOutputBytes || r.settled
            : r.source !== undefined || r.localOutputBytes !== undefined))
        || budget.reservations.reduce((sum, r) => sum + r.tokens, 0) !== budget.tokensReserved
        || budget.reservations.reduce((sum, r) => sum + (r.source === "device" ? r.inputBytes + r.localOutputBytes : 0), 0) !== (budget.deviceBytesReserved ?? 0)) {
        gameStorageFail("run_budget_corrupt");
      }
      runs.add(budget.runId); fences.add(budget.fenceKey);
    }
    if (record.actionPermits === undefined) record.actionPermits = [];
    if (!Array.isArray(record.actionPermits) || record.actionPermits.length > 256) gameStorageFail("action_permit_corrupt");
    const permits = new Set(), delegatedRuns = new Set();
    for (const permit of record.actionPermits) {
      operationId(permit.permitId);
      try { validateBrowserActionSelection(permit.selection); } catch { gameStorageFail("action_permit_corrupt"); }
      if (permits.has(permit.permitId) || typeof permit.fenceKey !== "string"
        || !["agent", "direct"].includes(permit.mode) || permit.selection.agentId !== scope.agentId
        || (permit.mode === "agent" && (permit.selection.kind !== "first_production"
          || typeof permit.runId !== "string" || delegatedRuns.has(permit.runId)
          || !record.runBudgets.some((budget) => budget.runId === permit.runId && budget.fenceKey === permit.fenceKey)))
        || (permit.mode === "direct" && permit.runId !== null)
        || (permit.originalOperationId !== null && !record.operations.some((entry) =>
          entry.original.operationId === permit.originalOperationId && entry.original.kind === "action"
          && entry.original.runBudget.permitId === permit.permitId && encode(entry.scope) === permit.fenceKey))) {
        gameStorageFail("action_permit_corrupt");
      }
      permits.add(permit.permitId); if (permit.mode === "agent") delegatedRuns.add(permit.runId);
    }
    for (const entry of record.operations) {
      if (entry.original.kind === "action" && entry.original.runBudget.permitId
        && !record.actionPermits.some((permit) => permit.permitId === entry.original.runBudget.permitId
          && permit.originalOperationId === entry.original.operationId)) gameStorageFail("action_permit_corrupt");
    }
    // Detect non-JSON values and forbidden credential fields on reads too.
    encode(record);
    return record;
  }
  function validateOriginal(original) {
    operationId(original?.operationId);
    if (typeof original.kind !== "string" || !original.kind.trim() || original.kind.length > 128
      || !original.signedRequest || typeof original.signedRequest !== "object"
      || !original.correlation || typeof original.correlation !== "object"
      || !Object.hasOwn(original, "context") || !original.runBudget || typeof original.runBudget !== "object") {
      gameStorageFail("recovery_record_invalid");
    }
    const serialized = encode(original);
    if (serialized.length > 1048576) gameStorageFail("recovery_record_too_large");
  }
  async function mutate(action) {
    if (typeof locks?.request !== "function") gameStorageFail("recovery_locks_unavailable");
    try {
      return await locks.request(`oasis7:${key}`, { mode: "exclusive" },
        () => database.update(key, (stored) => action(validate(stored))));
    } catch (error) {
      if (typeof error?.code === "string") throw error;
      gameStorageFail("recovery_storage_failed");
    }
  }
  function run(record, runId, requireFence = true) {
    operationId(runId);
    const budget = record.runBudgets.find((item) => item.runId === runId);
    if (!budget) gameStorageFail("run_budget_missing");
    if (requireFence && budget.fenceKey !== fenceKey) gameStorageFail("run_fence_conflict");
    return budget;
  }
  function actionPermit(record, id) {
    operationId(id);
    const permit = record.actionPermits.find((item) => item.permitId === id);
    if (!permit) gameStorageFail("action_permit_missing");
    if (permit.fenceKey !== fenceKey) gameStorageFail("action_permit_fence_conflict");
    return permit;
  }
  const api = {
    async load() { return copy(validate(await database.get(key))); },
    async initializeRun(runId, { fence } = {}) {
      operationId(runId);
      if (encode(fence) !== encode(capturedScope.fence)) gameStorageFail("run_fence_conflict");
      const record = await mutate((stored) => {
        const existing = stored.runBudgets.find((item) => item.runId === runId);
        if (existing) { run(stored, runId); return stored; }
        if (stored.runBudgets.some((item) => item.fenceKey === fenceKey)) gameStorageFail("run_identity_conflict");
        if (stored.runBudgets.length >= 256) gameStorageFail("run_budget_capacity_exhausted");
        const startedAt = now();
        if (!integer(startedAt) || !integer(startedAt + BROWSER_GAME_RUN_LIMITS.maxDurationMs)) gameStorageFail("run_clock_invalid");
        stored.runBudgets.push({ runId, fenceKey, startedAt,
          deadline: startedAt + BROWSER_GAME_RUN_LIMITS.maxDurationMs,
          callsReserved: 0, tokensReserved: 0, reservations: [] });
        return stored;
      });
      return copy(run(record, runId));
    },
    async getRunBudget(runId) { return copy(run(validate(await database.get(key)), runId)); },
    async initializeActionPermit(permitId, { fence, selection, mode, runId = null } = {}) {
      operationId(permitId);
      if (encode(fence) !== encode(capturedScope.fence)) gameStorageFail("action_permit_fence_conflict");
      const checkedSelection = validateBrowserActionSelection(selection);
      if (checkedSelection.agentId !== scope.agentId || !["agent", "direct"].includes(mode)
        || (mode === "agent" && (checkedSelection.kind !== "first_production" || typeof runId !== "string"))
        || (mode === "direct" && runId !== null)) gameStorageFail("action_permit_invalid");
      const wanted = { permitId, fenceKey, selection: checkedSelection, mode, runId };
      const record = await mutate((stored) => {
        const existing = stored.actionPermits.find((item) => item.permitId === permitId);
        if (existing) {
          const { originalOperationId: _original, ...bound } = actionPermit(stored, permitId);
          if (encode(bound) !== encode(wanted)) gameStorageFail("action_permit_scope_mismatch");
          return stored;
        }
        if (mode === "agent") {
          run(stored, runId);
          if (stored.actionPermits.some((item) => item.mode === "agent" && item.runId === runId)) gameStorageFail("action_permit_identity_conflict");
        }
        if (stored.actionPermits.length >= 256) gameStorageFail("action_permit_capacity_exhausted");
        stored.actionPermits.push({ ...wanted, originalOperationId: null }); return stored;
      });
      return copy(actionPermit(record, permitId));
    },
    async getActionPermit(permitId) { return copy(actionPermit(validate(await database.get(key)), permitId)); },
    async reserveModelCall(runId, inputBytes, maxOutputTokens = 512, device = undefined) {
      if (!integer(inputBytes) || inputBytes === 0 || !integer(maxOutputTokens) || maxOutputTokens === 0
        || maxOutputTokens > BROWSER_GAME_RUN_LIMITS.maxOutputTokens
        || !integer(inputBytes + maxOutputTokens)) gameStorageFail("run_reservation_invalid");
      if (device !== undefined && (device?.source !== "device" || !integer(device.localOutputBytes)
        || device.localOutputBytes < 1 || device.localOutputBytes > BROWSER_GAME_RUN_LIMITS.maxDeviceOutputBytes
        || !integer(inputBytes + device.localOutputBytes))) gameStorageFail("run_reservation_invalid");
      let reservation;
      await mutate((stored) => {
        const budget = run(stored, runId);
        const time = now();
        if (!integer(time) || time < budget.startedAt || time >= budget.deadline) gameStorageFail("run_deadline_exceeded");
        const tokens = inputBytes + maxOutputTokens;
        const localBytes = device ? inputBytes + device.localOutputBytes : 0;
        if (budget.callsReserved >= BROWSER_GAME_RUN_LIMITS.maxCalls
          || budget.tokensReserved + tokens > BROWSER_GAME_RUN_LIMITS.maxTokens
          || (budget.deviceBytesReserved ?? 0) + localBytes > BROWSER_GAME_RUN_LIMITS.maxDeviceBytes) gameStorageFail("run_budget_exhausted");
        reservation = { id: budget.callsReserved + 1, inputBytes, maxOutputTokens, tokens, settled: false,
          ...(device ? { source: "device", localOutputBytes: device.localOutputBytes } : {}) };
        if (device) budget.deviceBytesReserved = (budget.deviceBytesReserved ?? 0) + localBytes;
        budget.reservations.push(reservation); budget.callsReserved += 1; budget.tokensReserved += tokens;
        return stored;
      });
      return { ...copy(reservation), runId };
    },
    async settleModelCall(runId, reservation, usage) {
      const record = await mutate((stored) => {
        // Late usage may settle an old fence, but cannot authorize another send.
        const budget = run(stored, runId, false);
        const found = budget.reservations.find((item) => item.id === reservation?.id);
        if (!found || reservation.runId !== runId || found.settled) gameStorageFail("run_reservation_invalid");
        // Native browser byte reservations are conservatively retained, regardless of reported token usage.
        if (found.source === "device") return stored;
        if (!usage || !integer(usage.inputTokens) || !integer(usage.outputTokens)
          || !integer(usage.inputTokens + usage.outputTokens)
          || usage.inputTokens + usage.outputTokens > found.tokens) return stored;
        const used = usage.inputTokens + usage.outputTokens;
        budget.tokensReserved -= found.tokens - used; found.tokens = used; found.settled = true;
        return stored;
      });
      return copy(run(record, runId, false));
    },
    async remember(original) {
      validateOriginal(original);
      // Snapshot caller-owned objects before awaiting; later edits cannot mutate
      // the persisted nonce, signed payload, correlation, Context or budget.
      const captured = copy(original);
      const record = await mutate((stored) => {
        const previous = stored.operations.find((entry) => entry.original.operationId === captured.operationId);
        if (previous) {
          if (encode(previous.original) !== encode(captured) || encode(previous.scope) !== fenceKey) gameStorageFail("recovery_original_conflict");
          return stored;
        }
        if (stored.operations.length >= 256) gameStorageFail("recovery_capacity_exhausted");
        if (captured.kind === "action" && captured.runBudget.permitId) {
          const permit = actionPermit(stored, captured.runBudget.permitId);
          if (permit.originalOperationId !== null) gameStorageFail("action_permit_consumed");
          if (permit.mode === "agent" && (captured.runBudget.runId !== permit.runId
            || captured.runBudget.modelInvoked !== true || run(stored, permit.runId).callsReserved < 1)) gameStorageFail("action_permit_model_required");
          if (!captured.context?.fence || encode(captured.context.fence) !== encode(capturedScope.fence)) gameStorageFail("action_permit_fence_conflict");
          // The first original consumes this permission in the same durable
          // transaction, before send. Rejection/Unknown never refunds it.
          permit.originalOperationId = captured.operationId;
        }
        stored.operations.push({ original: captured, scope: capturedScope, state: "unknown", receipt: null });
        return stored;
      });
      return copy(record.operations.find((entry) => entry.original.operationId === captured.operationId).original);
    },
    async settle(id, result) {
      operationId(id);
      if (!states.has(result?.state) || (result.state === "committed" && !result.receipt)) gameStorageFail("recovery_result_invalid");
      const captured = copy(stable({ state: result.state, receipt: result.receipt ?? null }));
      const record = await mutate((stored) => {
        const entry = stored.operations.find((item) => item.original.operationId === id);
        if (!entry) gameStorageFail("recovery_original_missing");
        if (terminal(entry.state)) {
          if (entry.state !== captured.state || encode(entry.receipt) !== encode(captured.receipt)) gameStorageFail("recovery_settlement_conflict");
          return stored;
        }
        entry.state = captured.state; entry.receipt = captured.receipt;
        return stored;
      });
      return copy(record.operations.find((entry) => entry.original.operationId === id));
    },
    async reconcile(lookup) {
      if (typeof lookup !== "function") gameStorageFail("recovery_lookup_required");
      const loaded = await api.load();
      for (const entry of loaded.operations) {
        if (terminal(entry.state)) continue;
        // Lookup verifies service signature, correlation and canonical receipts
        // in the Game Client. This module never fabricates a new signed request.
        let result;
        try { result = await lookup({ ...copy(entry.original), scope: copy(entry.scope) }); }
        catch { continue; } // Preserve Unknown/Pending, never assume no effect.
        if (states.has(result?.state)) await api.settle(entry.original.operationId, result);
      }
      return api.load();
    },
    async hasUnresolved() { return (await api.load()).operations.some((entry) => !terminal(entry.state)); },
  };
  return api;
}
