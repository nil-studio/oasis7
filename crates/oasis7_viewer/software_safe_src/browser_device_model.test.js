import assert from "node:assert/strict";
import { test } from "vitest";
import { browserDeviceModelAvailability, openBrowserDeviceModel } from "./browser_device_model.js";

function fake(state = "available", chunks = ["hello", " world"]) {
  const seen = { available: 0, created: 0, destroyed: 0, prompted: 0 };
  const api = {
    async availability(options) { seen.available++; seen.options = options; return state; },
    async create(options) {
      seen.created++;
      assert.deepEqual(options.expectedInputs, seen.options.expectedInputs);
      assert.deepEqual(options.expectedOutputs, seen.options.expectedOutputs);
      return {
        destroy() { seen.destroyed++; },
        promptStreaming(input, options) {
          seen.prompted++;
          assert.equal(typeof input, "string"); assert.equal(options.signal.aborted, false);
          return new ReadableStream({ start(controller) { for (const c of chunks) controller.enqueue(c); controller.close(); } });
        },
      };
    },
  };
  return { api, seen };
}
test("availability is read-only and unknown capabilities fail closed", async () => {
  for (const state of ["available", "downloadable", "downloading", "unavailable", "unknown"]) {
    const { api, seen } = fake(state);
    assert.equal(await browserDeviceModelAvailability({ languageModel: api }), state === "unknown" ? "unavailable" : state);
    assert.equal(seen.created, 0);
  }
});
test("confirmation and installed model required; no creation on unavailable/downloadable", async () => {
  for (const state of ["available", "downloadable", "downloading", "unavailable"]) {
    const { api, seen } = fake(state);
    await assert.rejects(openBrowserDeviceModel({ languageModel: api }), { code: "device_confirmation_required" });
    if (state !== "available") await assert.rejects(openBrowserDeviceModel({ languageModel: api, confirmed: true }), { code: state === "unavailable" ? "device_model_unavailable" : "device_model_not_ready" });
    assert.equal(seen.created, 0);
  }
});
test("explicit open uses one native inference, returns text and closes session", async () => {
  const { api, seen } = fake();
  const model = await openBrowserDeviceModel({ languageModel: api, confirmed: true });
  assert.equal(await model.generate("fixture"), "hello world");
  assert.equal(seen.created, 1);
  assert.equal(seen.prompted, 1);
  assert.equal(seen.destroyed, 1);
  await assert.rejects(model.generate("another"), { code: "cancelled" });
  model.close(); assert.equal(seen.destroyed, 1);
});
test("oversized Unicode input is rejected before inference; output bounds destroy session", async () => {
  const { api, seen } = fake("available", ["汉".repeat(6000)]);
  const model = await openBrowserDeviceModel({ languageModel: api, confirmed: true });
  await assert.rejects(model.generate("汉".repeat(23000)), { code: "input_limit" });
  assert.equal(seen.prompted, 0);
  await assert.rejects(model.generate("fixture"), { code: "output_limit" });
  assert.equal(seen.destroyed, 1);
});
test("cancellation while creating destroys late session", async () => {
  const controller = new AbortController();
  let resolve, started;
  const called = new Promise(r => { started = r; });
  let destroyed = 0;
  const api = { availability: async () => "available", create() { started(); return new Promise(r => { resolve = r; }); } };
  const opening = openBrowserDeviceModel({ languageModel: api, confirmed: true, signal: controller.signal });
  await called; controller.abort();
  await assert.rejects(opening, { code: "cancelled" });
  resolve({ destroy() { destroyed++; } }); await Promise.resolve();
  assert.equal(destroyed, 1);
});
test("cancellation during stalled stream rejects without returning late text", async () => {
  const controller = new AbortController(); let destroyed = 0;
  const api = { availability: async () => "available", create: async () => ({
    destroy() { destroyed++; },
    promptStreaming() { return new ReadableStream({ start() {} }); },
  }) };
  const model = await openBrowserDeviceModel({ languageModel: api, confirmed: true, signal: controller.signal });
  const generating = model.generate("fixture");
  controller.abort();
  await assert.rejects(generating, { code: "cancelled" });
  assert.equal(destroyed, 1);
});
test("native failures do not disclose raw callback diagnostics", async () => {
  const api = { availability: async () => "available", create: async () => { throw new Error("fixture private details"); } };
  await assert.rejects(openBrowserDeviceModel({ languageModel: api, confirmed: true }), { message: "device_model_failed" });
});
test("already aborted call never probes or creates", async () => {
  const controller = new AbortController(); controller.abort();
  const { api, seen } = fake();
  await assert.rejects(openBrowserDeviceModel({ languageModel: api, confirmed: true, signal: controller.signal }), { code: "cancelled" });
  assert.equal(seen.available, 0); assert.equal(seen.created, 0);
});

test("unsupported native model or language yields a bounded diagnostic and closes the session", async () => {
  let destroyed = 0;
  const api = { availability: async () => "available", create: async () => ({
    destroy() { destroyed++; },
    promptStreaming() { throw new DOMException("private browser detail", "NotSupportedError"); },
  }) };
  const model = await openBrowserDeviceModel({ languageModel: api, confirmed: true });
  await assert.rejects(model.generate("fixture"), { code: "device_model_unsupported", message: "device_model_unsupported" });
  assert.equal(destroyed, 1);
});
