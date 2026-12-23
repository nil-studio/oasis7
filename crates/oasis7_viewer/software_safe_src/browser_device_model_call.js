// dark adapter: #10774. Normalizes local inference only; never invokes tools or a world port.
import { BrowserModelError, normalizeBrowserModelResponse, validateBrowserModelInputs } from "./browser_model_provider.js";
import { BrowserDeviceModelError } from "./browser_device_model.js";
import { BROWSER_GAME_RUN_LIMITS } from "./browser_model_limits.js";
const MODEL = "browser-native-device";
export const DEVICE_OUTPUT_BYTES = BROWSER_GAME_RUN_LIMITS.maxDeviceOutputBytes;
const bytes = (value) => new TextEncoder().encode(value).byteLength;
const fail = (code) => { throw new BrowserModelError(code); };
const abortIfNeeded = (signal) => { if (signal?.aborted) fail("cancelled"); };
// The session owner must supply an explicit, current-generation opener.
// The remote credential callback is deliberately not used here.
export function createBrowserDeviceModelCall({ open } = {}) {
  if (typeof open !== "function") fail("device_model_unavailable");
  return async ({ messages, tools = [], toolChoice, signal, maxOutputTokens = 128, localOutputBytes = DEVICE_OUTPUT_BYTES, beforeSend, afterResponse } = {}) => {
    validateBrowserModelInputs({ messages, tools, maxOutputTokens });
    if (!Number.isSafeInteger(localOutputBytes) || localOutputBytes < 1 || localOutputBytes > DEVICE_OUTPUT_BYTES) fail("output_limit");
    if (typeof beforeSend !== "function" || typeof afterResponse !== "function") fail("run_budget_missing");
    const names = tools.map((tool) => tool.function.name);
    const chosen = toolChoice?.type === "function" ? toolChoice.function?.name : null;
    if (toolChoice !== undefined && toolChoice !== "none" && (!chosen || !names.includes(chosen))) fail("input_invalid");
    const allowed = toolChoice === "none" ? [] : chosen ? [chosen] : names;
    const schema = { type: "object", properties: {
      content: { type: "string" },
      calls: { type: "array", maxItems: allowed.length ? 8 : 0, items: {
        type: "object", properties: { name: { type: "string", ...(allowed.length ? { enum: allowed } : {}) },
          arguments_json: { type: "string" } }, required: ["name", "arguments_json"], additionalProperties: false,
      } },
    }, required: ["content", "calls"], additionalProperties: false };
    let input;
    try { input = JSON.stringify({ instruction: "Respond with an object containing content and calls. A call is a proposed tool invocation, not an executed action. Use only the supplied tool definitions; arguments_json is a JSON object encoded as a string.", messages, tools, toolChoice }); }
    catch { fail("input_invalid"); }
    const inputBytes = bytes(input) + bytes(JSON.stringify(schema));
    if (inputBytes > 65536) fail("input_limit");
    abortIfNeeded(signal);
    const reservation = await beforeSend({ inputBytes, maxOutputTokens, localOutputBytes });
    let session, result;
    try {
      abortIfNeeded(signal);
      session = await open({ signal });
      abortIfNeeded(signal);
      const output = await session.generate(input, { responseConstraint: schema, maxOutputBytes: localOutputBytes });
      abortIfNeeded(signal);
      if (typeof output !== "string" || bytes(output) > localOutputBytes) fail("output_limit");
      let raw;
      try { raw = JSON.parse(output); } catch { fail("protocol_incompatible"); }
      if (!raw || typeof raw.content !== "string" || !Array.isArray(raw.calls) || Object.keys(raw).some(key => !["content", "calls"].includes(key))) fail("protocol_incompatible");
      if (raw.calls.length > 8 || (chosen && (raw.calls.length !== 1 || raw.calls[0]?.name !== chosen))) fail("tool_invalid");
      const calls = raw.calls.map((call, index) => {
        if (!call || !allowed.includes(call.name) || typeof call.arguments_json !== "string" || Object.keys(call).some(key => !["name", "arguments_json"].includes(key))) fail("tool_invalid");
        return { id: "device_" + messages.length + "_" + (index + 1), type: "function", function: { name: call.name, arguments: call.arguments_json } };
      });
      result = normalizeBrowserModelResponse({ model: MODEL, choices: [{ finish_reason: calls.length ? "tool_calls" : "stop",
        message: { role: "assistant", content: raw.content, ...(calls.length ? { tool_calls: calls } : {}) } }] }, tools, MODEL);
    } catch (error) {
      await afterResponse({ reservation, usage: null, status: "unknown" });
      if (signal?.aborted) fail("cancelled");
      if (error instanceof BrowserModelError) throw error;
      if (error instanceof BrowserDeviceModelError) fail(error.code);
      fail("device_model_failed");
    } finally { try { session?.close(); } catch { /* no browser diagnostics */ } }
    await afterResponse({ reservation, usage: null, status: "completed" });
    abortIfNeeded(signal);
    return result;
  };
}
