import assert from "node:assert/strict";
import { test } from "vitest";
import { createBrowserGameSession } from "./browser_game_session.js";
import { createBrowserDeviceModelSession } from "./browser_device_model_session.js";
import { createBrowserAgentRunner } from "./browser_agent_runner.js";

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
test("real shared Runner consumes the local proposal for the single prepared fixture and recovers the original once", async () => {
  const selected = { factory: "factory", recipe: "recipe.smelter.iron_ingot", batches: 1 };
  const selectedFence = { ...fence, agent_id: "agent", task_status: "active" };
  const selection = { ...delegation.selection, maxConsume: [{ kind: "iron_ore", amount: 4 }] };
  const accepted = { ...delegation, selection };
  const journal = { actionPermits: [], operations: [
    { original: { operationId: "preview:first:prefix", kind: "prefix", runBudget: { previewRequest: { kind: "schedule", selection: selected } } }, state: "committed" },
  ] };
  let nativeCalls = 0, actionCalls = 0, contextCalls = 0;
  const outputs = [JSON.stringify({ content: "", calls: [{ name: "read_fixture", arguments_json: "{}" }] }), JSON.stringify({ content: "OK", calls: [] }),
    JSON.stringify({ content: "Confirmed fixture", calls: [{ name: "schedule", arguments_json: JSON.stringify(selected) }] })];
  const model = createBrowserDeviceModelSession({ open: async () => ({ generate: async () => { nativeCalls++; return outputs.shift(); }, close() {} }) });
  const recovery = {
    load: async () => structuredClone(journal),
    initializeActionPermit: async (permitId, value) => {
      const prior = journal.actionPermits.find(item => item.permitId === permitId);
      if (prior) return structuredClone(prior);
      const entry = { permitId, ...value, originalOperationId: null };
      journal.actionPermits.push(entry); return structuredClone(entry);
    },
    getActionPermit: async id => structuredClone(journal.actionPermits.find(item => item.permitId === id)),
  };
  const captured = { prepared: { identity: { fence: selectedFence, valid_until_tick: "10" }, snapshot: { active_goal: { owner_proof: { request: { content: "fixture" } } } } }, current_public_context: {} };
  const recipeAction = { type: "ScheduleRecipe", data: { requester_agent_id: "agent", factory_id: "factory", recipe_id: selected.recipe,
    plan: { accepted_batches: 1, power_required: 8, consume: [{ kind: "iron_ore", amount: 4 }] }, logistics_route_ids: [], logistics_path_ids: [] } };
  const client = {
    agentId: "agent", recover: async () => {},
    hasUnresolved: async () => actionCalls === 0,
    freshFence: async () => ({ fence: selectedFence, logicalTick: "1" }), bindFence: async () => {},
    context: async id => { assert.equal(id, "preview:first"); contextCalls++; return captured; },
    prepareContext: async () => { throw new Error("a new context was not authorized"); },
    retireExpiredContexts: async () => { throw new Error("retirement was not authorized"); },
    quote: async () => ({ captured, quoted: { quote: { action: recipeAction, rejection: null,
      preview: { power_required: 8, consume: selection.maxConsume } } } }),
    action: async (id, _, actual, budget) => {
      assert.deepEqual(actual, recipeAction); assert.equal(id, "preview:first"); assert.equal(budget.permitId, accepted.permitId);
      actionCalls++; const permit = journal.actionPermits[0]; permit.originalOperationId = id + ":action";
      journal.operations.push({ original: { operationId: permit.originalOperationId, kind: "action", runBudget: budget }, state: "committed" });
      return { outcome: { status: "committed" } };
    },
  };
  try {
    await model.probe(0, { confirmed: true });
    const permission = await model.beginExecution(model.snapshot().revision, { confirmed: true });
    const runner = createBrowserAgentRunner({ gameClient: client, recovery, modelCall: options => model.modelCall(options), getCredential: permission,
      visibility: () => true, online: () => true, now: () => 1000,
      budget: { initialize: async () => {}, reserve: args => model.reserveExecution(args), settle: receipt => model.settleExecution(receipt) } });
    const run = { runId: "run", confirmedFence: selectedFence, delegation: accepted };
    assert.equal((await runner.start(run)).submissionState, "committed");
    assert.equal((await runner.start(run)).submissionState, "committed");
    assert.equal(actionCalls, 1); assert.equal(contextCalls, 1); assert.equal(nativeCalls, 3);
  } finally { model.dispose(); }
});
