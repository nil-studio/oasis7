// dark: #10774. Device inference primitive only; no game, credentials or network port.
const INPUT_LIMIT = 65536;
const OUTPUT_LIMIT = 16384;
const TIMEOUT_MS = 30000;
const bytes = (text) => new TextEncoder().encode(text).byteLength;
const languageOptions = () => ({
  expectedInputs: [{ type: "text", languages: ["en"] }],
  expectedOutputs: [{ type: "text", languages: ["en"] }],
});
import { readBoundedStringStream } from "./runtime_primitives/bounded_stream_primitive.js";
export class BrowserDeviceModelError extends Error {
  constructor(code) { super(code); this.name = "BrowserDeviceModelError"; this.code = code; }
}
const fail = (code) => { throw new BrowserDeviceModelError(code); };
const checkAbort = (signal) => { if (signal?.aborted) fail("cancelled"); };
function safeError(error, signal) {
  if (signal?.aborted) fail("cancelled");
  if (error instanceof BrowserDeviceModelError) throw error;
  fail(error?.name === "QuotaExceededError" ? "device_context_limit" : error?.name === "NotSupportedError" ? "device_model_unsupported" : "device_model_failed");
}
// Availability does not instantiate or download the model.
export async function browserDeviceModelAvailability({ languageModel = globalThis.LanguageModel, signal } = {}) {
  if (typeof languageModel?.availability !== "function" || typeof languageModel?.create !== "function") return "unavailable";
  checkAbort(signal);
  let timer, abort;
  try {
    const deadline = new Promise((resolve) => { timer = setTimeout(() => resolve("unavailable"), TIMEOUT_MS); });
    const stopped = new Promise((resolve) => { abort = () => resolve("unavailable"); signal?.addEventListener("abort", abort, { once: true }); });
    const state = await Promise.race([languageModel.availability(languageOptions()), deadline, stopped]);
    checkAbort(signal);
    return ["available", "downloadable", "downloading", "unavailable"].includes(state) ? state : "unavailable";
  } catch (error) { if (signal?.aborted) fail("cancelled"); return "unavailable"; }
  finally { clearTimeout(timer); signal?.removeEventListener("abort", abort); }
}
// One fresh, single-use session. Caller must explicitly request initialization;
// this initial provider only consumes already-installed models.
export async function openBrowserDeviceModel({ languageModel = globalThis.LanguageModel,
  confirmed = false, signal } = {}) {
  if (confirmed !== true) fail("device_confirmation_required");
  checkAbort(signal);
  const state = await browserDeviceModelAvailability({ languageModel, signal });
  checkAbort(signal);
  if (state !== "available") fail(state === "downloadable" || state === "downloading" ? "device_model_not_ready" : "device_model_unavailable");
  const aborter = new AbortController();
  let session, closed = false, used = false;
  function close() {
    if (closed) return;
    closed = true;
    aborter.abort();
    signal?.removeEventListener("abort", close);
    try { session?.destroy?.(); } catch { /* do not leak browser diagnostics */ }
  }
  signal?.addEventListener("abort", close, { once: true });
  let initializationTimer;
  try {
    checkAbort(signal);
    const pending = Promise.resolve(languageModel.create({ ...languageOptions(), signal: aborter.signal })).then((created) => {
      if (closed || signal?.aborted) {
        try { created?.destroy?.(); } catch { /* no browser diagnostics */ }
        fail("cancelled");
      }
      session = created;
      return created;
    });
    const deadline = new Promise((_, reject) => {
      initializationTimer = setTimeout(() => reject(new BrowserDeviceModelError("timeout")), TIMEOUT_MS);
    });
    const stopped = new Promise((_, reject) => {
      aborter.signal.addEventListener("abort", () => reject(new BrowserDeviceModelError("cancelled")), { once: true });
    });
    await Promise.race([pending, deadline, stopped]);
    if (typeof session?.promptStreaming !== "function" || typeof session?.destroy !== "function") fail("device_model_unavailable");
  } catch (error) {
    try { close(); } catch { /* no raw browser diagnostics */ }
    safeError(error, signal);
  } finally { clearTimeout(initializationTimer); }
  return Object.freeze({
    close,
    async generate(input, { responseConstraint, maxOutputBytes = OUTPUT_LIMIT } = {}) {
      if (closed || signal?.aborted) fail("cancelled");
      if (used) fail("device_session_used");
      if (typeof input !== "string" || !input.trim() || bytes(input) > INPUT_LIMIT) fail("input_limit");
      if (!Number.isSafeInteger(maxOutputBytes) || maxOutputBytes < 1 || maxOutputBytes > OUTPUT_LIMIT) fail("output_limit");
      used = true;
      let timer, onStop;
      try {
        const deadline = new Promise((_, reject) => {
          timer = setTimeout(() => reject(new BrowserDeviceModelError("timeout")), TIMEOUT_MS);
        });
        const stopped = new Promise((_, reject) => {
          onStop = () => reject(new BrowserDeviceModelError("cancelled"));
          aborter.signal.addEventListener("abort", onStop, { once: true });
        });
        const collect = async () => readBoundedStringStream(
          session.promptStreaming(input, { signal: aborter.signal, ...(responseConstraint ? { responseConstraint } : {}) }),
          {
            maxBytes: maxOutputBytes,
            byteLength: bytes,
            signal: aborter.signal,
            createInvalidStreamError: () => new BrowserDeviceModelError("device_model_failed"),
            createInvalidChunkError: () => new BrowserDeviceModelError("device_model_failed"),
            createCancelledError: () => new BrowserDeviceModelError("cancelled"),
            createLimitError: () => new BrowserDeviceModelError("output_limit"),
          },
        );
        return await Promise.race([deadline, stopped, collect()]);
      } catch (error) {
        safeError(error, signal);
      } finally {
        clearTimeout(timer);
        if (onStop) aborter.signal.removeEventListener("abort", onStop);
        try { close(); } catch { /* no raw browser diagnostics */ }
      }
    },
  });
}
