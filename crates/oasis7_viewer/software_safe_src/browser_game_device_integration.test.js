import assert from "node:assert/strict";
import { test } from "vitest";
import { createBrowserGameSession } from "./browser_game_session.js";
import { createBrowserDeviceModelSession } from "./browser_device_model_session.js";

const fence = { task_id: "task", executor_binding: { executor_public_key: "executor" } };
const delegation = { permitId: "first", contextOperationId: "preview:first", selection: {
  kind: "first_production", agentId: "agent", factory: "factory", recipe: "recipe.smelter.iron_ingot",
  batches: 1, maxElectricity: 8, maxConsume: [{ kind: "iron_ore", amount: 4 }],
} };
function fixtures({ source, factory = true, byokEnabled = false } = {}) {
  const counts = { lock: 0, runner: 0, model: 0, reservations: 0 };
  let factoryReady = factory, phase = "idle";
  const outputs = [
    JSON.stringify({ content: "", calls: [{ name: "read_fixture", arguments_json: "{}" }] }),
    JSON.stringify({ content: "OK", calls: [] }), JSON.stringify({ content: "OK", calls: [] }),
  ];
  const model = createBrowserDeviceModelSession({ open: async () => ({
    generate: async () => { counts.model++; return outputs.shift(); }, close() {},
  }) });
  const documentRef = new EventTarget(); Object.defineProperty(documentRef, "visibilityState", { value: "visible" });
  const freshFence = async () => ({ fence, formalSetup: true, formalSnapshot: factoryReady, formalFactory: factoryReady, formalNative: true });
  const session = createBrowserGameSession({ config: { byokEnabled, world: { world_id: "world", genesis_digest: "genesis" } },
    accountId: "account", agentId: "agent", ownerSigner: {}, formalOnly: true,
    ...(source ? { modelSource: source } : {}), modelSession: model,
    documentRef, windowRef: new EventTarget(), navigatorRef: { onLine: true }, now: () => 1000,
    protocolLoader: async () => ({ requestDigest: domain => domain }),
    identityStore: { getOrCreate: async () => ({ publicKeyHex: "executor" }) },
    participantFactory: () => ({ prepare: async () => {}, getParticipantProofs: async () => ({}), gatewayCall: async () => "" }),
    clientFactory: options => ({
      checkEffect: options.beforeEffect,
      executorPublicKey: "executor", agentId: "agent", readTask: freshFence, freshFence,
      recover: async () => {}, bindFence: async () => {}, snapshot: async () => ({ active_goal: { owner_proof: { request: { content: { goal_text: "fixture" } } } } }),
    }),
    recoveryFactory: () => ({ hasUnresolved: async () => false, initializeRun: async () => {},
      reserveModelCall: async () => { counts.reservations++; return "durable"; }, settleModelCall: async () => {} }),
    legacyGuard: async () => {},
    locks: { request: async (_name, _opts, run) => { counts.lock++; return run({}); } },
    runnerFactory: options => {
      counts.runner++;
      return { state: () => ({ phase }), stop: () => { phase = "stopped"; }, async start(run) {
        assert.deepEqual(run.delegation, delegation); phase = "running"; options.onState({ phase });
        await options.budget.initialize({ runId: run.runId, fence: run.confirmedFence });
        const result = await options.modelCall({ messages: [{ role: "user", content: "fixture" }], maxOutputTokens: 512,
          beforeSend: options.budget.reserve, afterResponse: options.budget.settle });
        const effect = { operationId: "preview:first:action", kind: "action", runBudget: { runId: run.runId, permitId: "first", modelInvoked: true } };
        await assert.rejects(options.gameClient.checkEffect({ ...effect, runBudget: { ...effect.runBudget, permitId: "unrelated" } }), { code: "action_permit_scope_mismatch" });
        await options.gameClient.checkEffect(effect);
        phase = "stopped"; options.onState({ phase });
        return result;
      } };
    },
  });
  return { session, model, counts, setFactory: flag => { factoryReady = flag; } };
}
test("formal device path remains bounded, explicit and independent of the BYOK setting", async () => {
  const { session, model, counts } = fixtures({ source: "device" });
  try {
    await model.probe(0, { confirmed: true }); assert.equal(counts.model, 2);
    const inspected = await session.prepare({ inspectOnly: true });
    assert.equal(counts.runner, 0);
    assert.equal((await session.prepare({ confirmedFence: inspected.fence })).ready, true);
    assert.equal(counts.runner, 1);
    await assert.rejects(session.start({ delegation }), { code: "run_confirmation_required" });
    await assert.rejects(session.start({ modelConfirmed: true }), { code: "run_confirmation_required" });
    assert.equal(counts.model, 2);
    const result = await session.start({ delegation, modelConfirmed: true });
    assert.equal(result.choices[0].message.content, "OK");
    assert.equal(counts.model, 3); assert.equal(counts.lock, 1); assert.equal(counts.reservations, 1);
  } finally { session.dispose(); }
});
test("formal default and unqualified explicit paths do not create model runners", async () => {
  for (const options of [{ byokEnabled: true }, { source: "device", factory: false }, { source: "manual", byokEnabled: true }]) {
    const { session, counts } = fixtures(options);
    try {
      const inspected = await session.prepare({ inspectOnly: true });
      await session.prepare({ confirmedFence: inspected.fence });
      assert.equal(counts.runner, 0);
      await assert.rejects(session.start({ delegation, modelConfirmed: true }), { code: "run_confirmation_required" });
      assert.equal(counts.model, 0);
    } finally { session.dispose(); }
  }
});
