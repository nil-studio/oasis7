// @ts-check
import { createSignal } from "solid-js";

export const KEYED_ACTION_STATES = Object.freeze({
  IDLE: "idle",
  PENDING: "pending",
  DISPATCHED: "dispatched",
  OUTCOME_UNKNOWN: "outcome_unknown",
  EXPIRED: "expired",
  FAILED: "failed",
});

const VALID_ACTION_STATES = new Set(Object.values(KEYED_ACTION_STATES));
const ERROR_BEARING_STATES = new Set([
  KEYED_ACTION_STATES.FAILED,
  KEYED_ACTION_STATES.EXPIRED,
  KEYED_ACTION_STATES.OUTCOME_UNKNOWN,
]);

function normalizeActionKey(rawKey) {
  const normalized = String(rawKey ?? "").trim();
  if (!normalized) {
    throw new TypeError("createKeyedActionStore requires a non-empty string key");
  }
  return normalized;
}

/**
 * Fine-grained L2 composite-key action state machine (`${agentId}::${siteId}`,
 * `policy:${policyId}`, `card:${cardId}:${kind}`, `reprioritize::${agentId}`).
 *
 * Guarantees:
 * 1. Composite-key isolation: transient `pending` lock on entity A never blocks entity B.
 * 2. Transient `busy` is strictly decoupled from persistent container visibility / `outcome`.
 * 3. `resetScope()` bumps `scopeEpoch` so stale in-flight `await` resolutions/rejections
 *    after an agent/target switch are deterministically dropped.
 */
export function createKeyedActionStore({ nowFn = () => Date.now() } = {}) {
  const [entriesMap, setEntriesMap] = createSignal({});
  const [lastError, setLastError] = createSignal("");
  let scopeEpoch = 0;

  const createIdleEntry = (key) => ({
    key,
    status: KEYED_ACTION_STATES.IDLE,
    busy: false,
    message: "",
    data: null,
    updatedAt: 0,
    scopeEpoch,
  });

  const getEntry = (rawKey) => {
    const key = normalizeActionKey(rawKey);
    return entriesMap()[key] || createIdleEntry(key);
  };

  const getStatus = (rawKey) => getEntry(rawKey).status;

  const isBusy = (rawKey) => getEntry(rawKey).status === KEYED_ACTION_STATES.PENDING;

  const hasAnyBusy = (prefix = "") => {
    const filterPrefix = String(prefix ?? "");
    return Object.values(entriesMap()).some(
      (entry) =>
        entry.status === KEYED_ACTION_STATES.PENDING
        && (!filterPrefix || entry.key.startsWith(filterPrefix)),
    );
  };

  const getError = (rawKey) => {
    const entry = getEntry(rawKey);
    return ERROR_BEARING_STATES.has(entry.status) ? entry.message : "";
  };

  const transition = (rawKey, nextStatus, patch = {}) => {
    const key = normalizeActionKey(rawKey);
    if (!VALID_ACTION_STATES.has(nextStatus)) {
      throw new RangeError(`Invalid keyed action status: ${String(nextStatus)}`);
    }
    let nextEntry = null;
    setEntriesMap((prev) => {
      const prior = prev[key];
      nextEntry = {
        key,
        status: nextStatus,
        busy: nextStatus === KEYED_ACTION_STATES.PENDING,
        message: patch.message != null ? String(patch.message) : "",
        data: patch.data !== undefined ? patch.data : (prior?.data ?? null),
        updatedAt: nowFn(),
        scopeEpoch,
      };
      return { ...prev, [key]: nextEntry };
    });
    if (patch.recordLastError || (ERROR_BEARING_STATES.has(nextStatus) && patch.message)) {
      setLastError(String(patch.message || ""));
    }
    return nextEntry;
  };

  const clearLastError = () => {
    setLastError("");
  };

  const resetKey = (rawKey) => {
    const key = normalizeActionKey(rawKey);
    setEntriesMap((prev) => {
      if (!(key in prev)) return prev;
      const next = { ...prev };
      delete next[key];
      return next;
    });
  };

  const resetByPrefix = (rawPrefix) => {
    const prefix = String(rawPrefix ?? "");
    if (!prefix) return;
    setEntriesMap((prev) => {
      let mutated = false;
      const next = {};
      for (const [k, v] of Object.entries(prev)) {
        if (k.startsWith(prefix)) {
          mutated = true;
        } else {
          next[k] = v;
        }
      }
      return mutated ? next : prev;
    });
  };

  const resetScope = () => {
    scopeEpoch += 1;
    setEntriesMap({});
    setLastError("");
    return scopeEpoch;
  };

  const run = async (rawKey, actionFn, options = {}) => {
    const key = normalizeActionKey(rawKey);
    const {
      allowReplayWhenDispatched = true,
      terminalSuccessState = KEYED_ACTION_STATES.IDLE,
      initialData = undefined,
      clearErrorOnStart = true,
      classifyResult = null,
      formatThrownError = (err) => String(err?.message || err || "action_failed"),
      rethrow = false,
    } = options;

    const current = getEntry(key);
    if (current.status === KEYED_ACTION_STATES.PENDING) {
      return { skipped: true, reason: "already_pending", status: current.status, entry: current };
    }
    if (!allowReplayWhenDispatched && current.status === KEYED_ACTION_STATES.DISPATCHED) {
      return { skipped: true, reason: "already_dispatched", status: current.status, entry: current };
    }

    const expectedScopeEpoch = scopeEpoch;
    if (clearErrorOnStart) {
      setLastError("");
    }
    transition(key, KEYED_ACTION_STATES.PENDING, {
      message: "",
      ...(initialData !== undefined ? { data: initialData } : {}),
    });

    try {
      const result = await actionFn({
        key,
        scopeEpoch: expectedScopeEpoch,
        isCurrentScope: () => scopeEpoch === expectedScopeEpoch,
        getEntry: () => getEntry(key),
      });
      if (scopeEpoch !== expectedScopeEpoch) {
        return { skipped: true, stale: true, reason: "scope_reset" };
      }

      if (typeof classifyResult === "function") {
        const verdict = classifyResult(result);
        if (verdict && verdict.ok === false) {
          const failStatus = VALID_ACTION_STATES.has(verdict.status)
            ? verdict.status
            : KEYED_ACTION_STATES.FAILED;
          const message = String(verdict.message || "action_rejected");
          const entry = transition(key, failStatus, {
            message,
            data: verdict.data !== undefined ? verdict.data : result,
            recordLastError: true,
          });
          return { skipped: false, ok: false, status: failStatus, message, result, entry };
        }
      }

      const resolvedStatus = typeof terminalSuccessState === "function"
        ? terminalSuccessState(result)
        : terminalSuccessState;
      const finalStatus = VALID_ACTION_STATES.has(resolvedStatus)
        ? resolvedStatus
        : KEYED_ACTION_STATES.IDLE;

      if (finalStatus === KEYED_ACTION_STATES.IDLE && initialData === undefined && result === undefined) {
        resetKey(key);
        return { skipped: false, ok: true, status: finalStatus, result, entry: createIdleEntry(key) };
      }

      const entry = transition(key, finalStatus, {
        message: "",
        data: result !== undefined ? result : (initialData !== undefined ? initialData : null),
      });
      return { skipped: false, ok: true, status: finalStatus, result, entry };
    } catch (error) {
      if (scopeEpoch !== expectedScopeEpoch) {
        return { skipped: true, stale: true, reason: "scope_reset" };
      }
      const message = formatThrownError(error);
      const errorStatus = VALID_ACTION_STATES.has(error?.dispositionState)
        ? error.dispositionState
        : KEYED_ACTION_STATES.FAILED;
      const entry = transition(key, errorStatus, {
        message,
        recordLastError: true,
      });
      if (rethrow) {
        throw error;
      }
      return { skipped: false, ok: false, status: errorStatus, error, message, entry };
    }
  };

  return Object.freeze({
    entries: entriesMap,
    lastError,
    getScopeEpoch: () => scopeEpoch,
    getEntry,
    getStatus,
    isBusy,
    hasAnyBusy,
    getError,
    transition,
    clearLastError,
    resetKey,
    resetByPrefix,
    resetScope,
    run,
  });
}
