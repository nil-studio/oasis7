// dark adapter: #10774. Local model lifecycle, without a world or credential port.
import { browserDeviceModelAvailability, openBrowserDeviceModel, BrowserDeviceModelError } from "./browser_device_model.js";
import { createBrowserDeviceModelCall, DEVICE_OUTPUT_BYTES } from "./browser_device_model_call.js";

const fail = (code) => { throw new BrowserDeviceModelError(code); };
const FIXTURE_TOOL = Object.freeze({ type: "function", function: {
  name: "read_fixture", parameters: { type: "object", properties: {}, additionalProperties: false },
} });
import { BROWSER_GAME_RUN_LIMITS } from "./browser_model_limits.js";
const CALL_LIMIT = BROWSER_GAME_RUN_LIMITS.maxCalls, BYTE_LIMIT = BROWSER_GAME_RUN_LIMITS.maxDeviceBytes;
export function createBrowserDeviceModelSession({ languageModel = globalThis.LanguageModel,
  availability = browserDeviceModelAvailability, open = openBrowserDeviceModel } = {}) {
  let revision = 0, checked = false, stopped = true, disposed = false, phase = "idle";
  let controller, executionRevision = null, callsReserved = 0, bytesReserved = 0;
  let reservations = new Set(), usedReservations = new Set();
  let inferenceRevision = null;
  const listeners = new Set();
  const notify = () => { for (const listener of listeners) try { listener(); } catch { /* observer only */ } };
  const snapshot = () => ({ source: "device", revision, checked, stopped, phase, callsReserved, bytesReserved });
  const ensureRevision = (expected) => { if (disposed || expected !== revision) fail("revision_conflict"); };
  function stop() {
    revision++; controller?.abort(); controller = undefined;
    checked = false; stopped = true; phase = "idle"; executionRevision = null; inferenceRevision = null;
    notify();
    return snapshot();
  }
  function assertExecution(expected) {
    ensureRevision(expected);
    if (stopped || executionRevision !== expected || controller?.signal.aborted) fail("stopped");
  }
  const combine = (signal, active) => signal ? AbortSignal.any([signal, active.signal]) : active.signal;
  return {
    snapshot,
    subscribe(listener) { listeners.add(listener); return () => listeners.delete(listener); },
    async availability({ signal } = {}) {
      const current = revision;
      const result = await availability({ languageModel, signal });
      // A negative fresh capability check invalidates only this model generation.
      if (current === revision && !disposed && !signal?.aborted && result !== "available" && checked) stop();
      return result;
    },
    async probe(expected, { confirmed = false, signal } = {}) {
      ensureRevision(expected);
      if (confirmed !== true || phase === "checking" || phase === "running") fail("device_confirmation_required");
      if (signal?.aborted) fail("cancelled");
      stop();
      const current = revision, active = new AbortController(); controller = active;
      const combined = combine(signal, active);
      stopped = false; phase = "checking"; notify();
      const currentProbe = () => {
        ensureRevision(current);
        if (combined.aborted || stopped || phase !== "checking") fail("stopped");
      };
      const caller = createBrowserDeviceModelCall({ open: async ({ signal: callSignal }) => {
        currentProbe(); return open({ languageModel, confirmed: true, signal: callSignal });
      } });
      let probeCalls = 0, probeBytes = 0;
      const beforeSend = ({ inputBytes, localOutputBytes }) => {
        currentProbe();
        probeBytes += inputBytes + localOutputBytes;
        if (++probeCalls > 2 || probeBytes > 8192) fail("budget_exhausted");
        return probeCalls;
      };
      const options = { tools: [FIXTURE_TOOL], signal: combined, maxOutputTokens: 128, localOutputBytes: 512, beforeSend,
        afterResponse: () => {} };
      try {
        const messages = [{ role: "user", content: "Call read_fixture exactly once; after the result, answer exactly OK." }];
        const first = await caller({ ...options, messages, toolChoice: { type: "function", function: { name: "read_fixture" } } });
        currentProbe();
        const message = first.choices[0].message;
        const final = await caller({ ...options, messages: [...messages, message, { role: "tool", tool_call_id: message.tool_calls[0].id, content: '{"fixture":"OK"}' }], toolChoice: "none" });
        currentProbe();
        if (final.choices[0].message.content.trim() !== "OK") fail("probe_incompatible");
        checked = true; phase = "ready"; notify();
        return { source: "device", tool_round_trip: true };
      } catch (error) {
        if (revision === current) stop();
        throw error;
      }
    },
    async beginExecution(expected, { confirmed = false } = {}) {
      ensureRevision(expected);
      if (confirmed !== true || stopped || !checked || phase !== "ready") fail("run_confirmation_required");
      controller?.abort(); controller = new AbortController();
      revision++; executionRevision = revision;
      callsReserved = 0; bytesReserved = 0; reservations = new Set(); usedReservations = new Set();
      phase = "running"; notify();
      const current = revision;
      return () => assertExecution(current);
    },
    async reserveExecution({ inputBytes, maxOutputTokens, localOutputBytes }) {
      const expected = executionRevision; assertExecution(expected);
      const bytes = inputBytes + localOutputBytes;
      if (!Number.isSafeInteger(inputBytes) || inputBytes < 1 || !Number.isSafeInteger(maxOutputTokens) || maxOutputTokens < 1 ||
          !Number.isSafeInteger(localOutputBytes) || localOutputBytes < 1 || localOutputBytes > DEVICE_OUTPUT_BYTES ||
          !Number.isSafeInteger(bytes) || callsReserved >= CALL_LIMIT || bytesReserved + bytes > BYTE_LIMIT) fail("budget_exhausted");
      const reservation = Object.freeze({ revision: expected, id: ++callsReserved, inputBytes, maxOutputTokens, localOutputBytes });
      bytesReserved += bytes; reservations.add(reservation); notify();
      return reservation;
    },
    async settleExecution({ reservation }) {
      // Unknown usage remains fully reserved; no inferred refund.
      if (!reservations.delete(reservation)) fail("reservation_invalid");
      return snapshot();
    },
    async modelCall(options) {
      const current = executionRevision; assertExecution(current);
      if (inferenceRevision === current) fail("already_running");
      inferenceRevision = current;
      const active = controller, signal = combine(options.signal, active);
      let localReservation;
      const caller = createBrowserDeviceModelCall({ open: async ({ signal: callSignal }) => {
        assertExecution(current);
        if (!reservations.has(localReservation) || usedReservations.has(localReservation)) fail("reservation_invalid");
        usedReservations.add(localReservation);
        return open({ languageModel, confirmed: true, signal: callSignal });
      } });
      try {
        if (typeof options.beforeSend !== "function" || typeof options.afterResponse !== "function") fail("run_budget_missing");
        const result = await caller({ ...options, signal, beforeSend: async (candidate) => {
          const reservation = await options.beforeSend(candidate);
          localReservation = reservation?.shared ?? reservation;
          assertExecution(current);
          if (!reservations.has(localReservation) || localReservation.inputBytes !== candidate.inputBytes ||
              localReservation.maxOutputTokens !== candidate.maxOutputTokens || localReservation.localOutputBytes !== candidate.localOutputBytes) fail("reservation_invalid");
          return reservation;
        } });
        assertExecution(current);
        return result;
      } finally { if (inferenceRevision === current) inferenceRevision = null; }
    },
    async stop() { return stop(); },
    async logout() { return stop(); },
    dispose() { disposed = true; stop(); listeners.clear(); },
  };
}
