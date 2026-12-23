import assert from "node:assert/strict";
import { test } from "vitest";
import { createBrowserDeviceModelCall } from "./browser_device_model_call.js";
import { callBrowserModel } from "./browser_model_provider.js";
import { openBrowserDeviceModel } from "./browser_device_model.js";

const fixture = { type: "function", function: { name: "read_fixture", parameters: { type: "object", properties: {}, additionalProperties: false } } };
const messages = [{ role: "user", content: "fixture" }];
const success = JSON.stringify({ content: "", calls: [{ name: "read_fixture", arguments_json: "{}" }] });
function owner(output = success) {
  const seen = { open: 0, close: 0, prompt: 0, reserve: 0, settled: [] };
  const caller = createBrowserDeviceModelCall({ open: async () => {
    seen.open++;
    return { async generate(input, options) { seen.prompt++; seen.input = input; seen.options = options; return output; },
      close() { seen.close++; } };
  } });
  const opts = { messages, tools: [fixture], maxOutputTokens: 256, localOutputBytes: 2048,
    beforeSend: async () => { seen.reserve++; return "r"; },
    afterResponse: async (receipt) => seen.settled.push(receipt) };
  return { caller, opts, seen };
}
test("local inference proposes the same validated tool envelope without a credential or transport", async () => {
  const { caller, opts, seen } = owner();
  const result = await caller({ ...opts, getCredential: () => { throw new Error("not needed"); }, fetchImpl: () => { throw new Error("no transport"); } });
  assert.deepEqual(result.choices[0].message.tool_calls[0].function, { name: "read_fixture", arguments: "{}" });
  assert.equal(result.usage, null);
  assert.equal(seen.options.responseConstraint.properties.calls.items.properties.name.enum[0], "read_fixture");
  assert.equal(seen.options.maxOutputBytes, 2048);
  assert.deepEqual(seen.settled, [{ reservation: "r", usage: null, status: "completed" }]);
  assert.equal(seen.close, 1);
});
test("common tool validator rejects unsafe or incompatible model proposals", async () => {
  for (const output of [
    JSON.stringify({ content: "", calls: [{ name: "unlisted", arguments_json: "{}" }] }),
    JSON.stringify({ content: "", calls: [{ name: "read_fixture", arguments_json: '{"extra":true}' }] }),
    JSON.stringify({ content: "", calls: [{ name: "read_fixture", arguments_json: "{" }] }),
  ]) {
    const { caller, opts, seen } = owner(output);
    await assert.rejects(caller(opts), { code: "tool_invalid" });
    assert.equal(seen.close, 1); assert.equal(seen.settled[0].status, "unknown");
  }
});
test("forced no-call and forced one-tool results cannot be substituted", async () => {
  const a = owner();
  await assert.rejects(a.caller({ ...a.opts, toolChoice: "none" }), { code: "tool_invalid" });
  const b = owner(JSON.stringify({ content: "OK", calls: [] }));
  await assert.rejects(b.caller({ ...b.opts, toolChoice: { type: "function", function: { name: "read_fixture" } } }), { code: "tool_invalid" });
  const result = await b.caller({ ...b.opts, toolChoice: "none" });
  assert.equal(result.choices[0].finish_reason, "stop");
});
test("a rejected reservation, invalid input and cancellation do not open a model", async () => {
  const { caller, opts, seen } = owner();
  await assert.rejects(caller({ ...opts, beforeSend: () => { throw new Error("fixture budget"); } }));
  await assert.rejects(caller({ ...opts, messages: [{ role: "user", content: "x".repeat(65536) }] }), { code: "input_limit" });
  const controller = new AbortController();
  await assert.rejects(caller({ ...opts, signal: controller.signal, beforeSend: async () => { controller.abort(); return "r"; } }), { code: "cancelled" });
  assert.equal(seen.open, 0); assert.equal(seen.prompt, 0);
});
test("oversized result is rejected even when an injected session returns it", async () => {
  const { caller, opts, seen } = owner("x".repeat(2049));
  await assert.rejects(caller(opts), { code: "output_limit" });
  assert.equal(seen.close, 1);
});
test("local and BYOK retain equal canonical validated proposal shape", async () => {
  const local = owner();
  const a = await local.caller(local.opts);
  const b = await callBrowserModel({ key: "fixture", messages, tools: [fixture], fetchImpl: async () => new Response(JSON.stringify({
    model: "deepseek-flash", choices: [{ finish_reason: "tool_calls", message: a.choices[0].message }],
  })) });
  assert.deepEqual(a.choices[0], b.choices[0]);
  assert.equal(b.model, "deepseek-flash");
});
test("availability cancelled while unresolved never creates a native model", async () => {
  const controller = new AbortController(); let invoked = 0;
  const languageModel = { availability: () => new Promise(() => {}), create() { invoked++; } };
  const opening = openBrowserDeviceModel({ languageModel, confirmed: true, signal: controller.signal });
  controller.abort();
  await assert.rejects(opening, { code: "cancelled" });
  assert.equal(invoked, 0);
});
test("realistic bilingual structured proposals are not limited by the BYOK token scalar", async () => {
  const name = "quote_schedule", factory = "f".repeat(128), recipe = "r".repeat(128);
  const tool = { type: "function", function: { name, parameters: { type: "object", properties: {
    factory: { type: "string", enum: [factory] },
    recipe: { type: "string", enum: [recipe] },
    batches: { type: "integer", enum: [1] },
  }, required: ["factory", "recipe", "batches"], additionalProperties: false } } };
  for (const content of ["材料投放已核实，先查看当前配方的报价，再决定是否继续生产。".repeat(4), "Check the limiting resource and review the current quote before choosing whether to proceed with production.".repeat(4)]) {
    const args = { factory, recipe, batches: 1 };
    const response = JSON.stringify({ content, calls: [{ name, arguments_json: JSON.stringify(args) }] });
    assert.ok(new TextEncoder().encode(response).byteLength > 512);
    const { caller, opts, seen } = owner(response);
    const a = await caller({ ...opts, tools: [tool], maxOutputTokens: 512, localOutputBytes: 2048 });
    const b = await callBrowserModel({ key: "fixture", messages, tools: [tool], maxOutputTokens: 512, fetchImpl: async () => new Response(JSON.stringify({
      model: "deepseek-flash", choices: [{ finish_reason: "tool_calls", message: a.choices[0].message }],
    })) });
    assert.deepEqual(a.choices[0], b.choices[0]);
    assert.deepEqual(JSON.parse(a.choices[0].message.tool_calls[0].function.arguments), args);
    assert.equal(seen.options.maxOutputBytes, 2048);
  }
});
