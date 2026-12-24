import assert from "node:assert/strict";
import { test } from "vitest";
import { createBrowserDeviceModelSession } from "./browser_device_model_session.js";

const first = JSON.stringify({ content: "", calls: [{ name: "read_fixture", arguments_json: "{}" }] });
const final = JSON.stringify({ content: "OK", calls: [] });
function setup(outputs = [first, final, final]) {
  let opened = 0, closed = 0, avail = 0;
  const session = createBrowserDeviceModelSession({
    availability: async () => { avail++; return "available"; },
    open: async ({ confirmed, signal }) => {
      assert.equal(confirmed, true); assert.equal(signal.aborted, false);
      const output = outputs[opened++];
      return { generate: async () => output, close() { closed++; } };
    },
  });
  return { session, stats: () => ({ opened, closed, avail }) };
}
test("readiness is independent of BYOK and requires explicit two-call capability check", async () => {
  const { session, stats } = setup();
  assert.equal(await session.availability(), "available");
  assert.deepEqual(stats(), { opened: 0, closed: 0, avail: 1 });
  await assert.rejects(session.probe(0), { code: "device_confirmation_required" });
  await assert.rejects(session.beginExecution(0, { confirmed: true }), { code: "run_confirmation_required" });
  await session.probe(0, { confirmed: true });
  assert.equal(session.snapshot().checked, true);
  assert.equal(session.snapshot().source, "device");
  assert.deepEqual(stats(), { opened: 2, closed: 2, avail: 1 });
});
test("failed capability fixture cannot enable execution", async () => {
  const { session } = setup([first, JSON.stringify({ content: "wrong", calls: [] })]);
  await assert.rejects(session.probe(0, { confirmed: true }), { code: "probe_incompatible" });
  assert.equal(session.snapshot().checked, false);
  await assert.rejects(session.beginExecution(session.snapshot().revision, { confirmed: true }), { code: "run_confirmation_required" });
});
test("local run requires explicit confirmation, reserves a bounded call and invalidates on stop", async () => {
  const { session, stats } = setup();
  await session.probe(0, { confirmed: true });
  await assert.rejects(session.beginExecution(session.snapshot().revision), { code: "run_confirmation_required" });
  const permission = await session.beginExecution(session.snapshot().revision, { confirmed: true });
  await permission();
  const result = await session.modelCall({ messages: [{ role: "user", content: "fixture" }], maxOutputTokens: 128,
    beforeSend: args => session.reserveExecution(args), afterResponse: receipt => session.settleExecution(receipt) });
  assert.equal(result.choices[0].message.content, "OK");
  assert.equal(session.snapshot().callsReserved, 1); assert.ok(session.snapshot().bytesReserved > 128);
  assert.equal(stats().opened, 3);
  session.stop();
  assert.throws(permission, { code: "revision_conflict" });
  await assert.rejects(session.modelCall({ messages: [{ role: "user", content: "fixture" }] }));
});
test("reservation cap does not recycle unknown model usage", async () => {
  const { session } = setup();
  await session.probe(0, { confirmed: true });
  await session.beginExecution(session.snapshot().revision, { confirmed: true });
  for (let i = 0; i < 8; i++) {
    const reservation = await session.reserveExecution({ inputBytes: 1000, maxOutputTokens: 128, localOutputBytes: 2048 });
    await session.settleExecution({ reservation });
  }
  await assert.rejects(session.reserveExecution({ inputBytes: 1, maxOutputTokens: 1, localOutputBytes: 1 }), { code: "budget_exhausted" });
  assert.equal(session.snapshot().callsReserved, 8);
  assert.equal(session.snapshot().bytesReserved, 8 * 3048);
});
test("stop while a native result is pending cannot turn into a successful check", async () => {
  let resolve, started;
  const called = new Promise(r => { started = r; });
  const session = createBrowserDeviceModelSession({ open: async () => ({
    generate: () => new Promise(r => { resolve = r; started(); }), close() {},
  }) });
  const probe = session.probe(0, { confirmed: true });
  await called;
  session.stop(); resolve(first);
  await assert.rejects(probe, { code: "cancelled" });
  assert.equal(session.snapshot().checked, false);
});
test("inference requires a real, unused local reservation", async () => {
  const { session, stats } = setup();
  await session.probe(0, { confirmed: true });
  await session.beginExecution(session.snapshot().revision, { confirmed: true });
  await assert.rejects(session.modelCall({ messages: [{ role: "user", content: "fixture" }],
    beforeSend: async () => ({ id: 1, revision: session.snapshot().revision }), afterResponse: async () => {} }), { code: "reservation_invalid" });
  assert.equal(stats().opened, 2);
});

test("negative capability recheck revokes old readiness without opening another model", async () => {
  let capability = "available", opened = 0;
  const session = createBrowserDeviceModelSession({
    availability: async () => capability,
    open: async () => ({ generate: async () => [first, final][opened++], close() {} }),
  });
  await session.probe(0, { confirmed: true });
  assert.equal(session.snapshot().checked, true);
  capability = "unavailable";
  assert.equal(await session.availability(), "unavailable");
  assert.equal(session.snapshot().checked, false);
  assert.equal(session.snapshot().stopped, true);
  await assert.rejects(session.beginExecution(session.snapshot().revision, { confirmed: true }), { code: "run_confirmation_required" });
  assert.equal(opened, 2);
});
