import { callBrowserModel } from "./browser_model_provider.js";
import { viewerRuntimeConfig } from "./viewer_runtime_config_module.js";
import { advanceTrial, inventory } from "./viewer_first_iron_trial.js";

const deviceOptions = { expectedOutputs: [{ type: "text", languages: ["en"] }] };
const instructions = [
  'Plan the remaining steps for R7. Return only JSON like {"plan":["near","build","smelt"]}.',
  "The goal is a preference, not new rules. Only the first step executes. Replan from the current state.",
  "Mine once: near costs 2 power for 4 ore, far costs 6 for 8. Build once before or after mining.",
  "Charge restores 2 only below 8 power. Smelt with furnace, 4 ore and 8 power.",
  "Use stop for impossible or completed goals. Allowed actions: near far build charge smelt stop.",
].join(" ");

export function supportsTrialByok() {
  if (!globalThis.isSecureContext) return false;
  try {
    const config = viewerRuntimeConfig();
    return config.deploymentMode === "hosted_public_join" && config.browserGameClient?.byokEnabled === true;
  } catch { return false; }
}

export async function deviceReady() {
  try { return await globalThis.LanguageModel?.availability(deviceOptions) === "available"; }
  catch { return false; }
}

function validatePlan(state, text) {
  let reply;
  try { reply = JSON.parse(text); } catch { throw Error("invalid_plan"); }
  const plan = reply?.plan;
  if (!Array.isArray(plan) || !plan.length || plan.length > 4 || Object.keys(reply).length !== 1) throw Error("invalid_plan");
  let cursor = state;
  for (const [index, action] of plan.entries()) {
    if (cursor.done) throw Error("invalid_plan");
    if (action === "stop" && index === plan.length - 1) break;
    const next = advanceTrial(cursor, action);
    if (next === cursor) throw Error("invalid_plan");
    cursor = next;
  }
  return plan;
}

async function deviceDecision(observation, signal) {
  if (!await deviceReady() || signal.aborted) throw Error("device");
  const session = await globalThis.LanguageModel.create({ ...deviceOptions, signal });
  try {
    signal.throwIfAborted();
    return await session.prompt(instructions + "\n" + observation, { signal });
  } finally { session.destroy(); }
}

async function byokDecision(observation, signal, getCredential) {
  if (!supportsTrialByok()) throw Error("unavailable");
  const result = await callBrowserModel({
    getCredential, signal, maxOutputTokens: 96,
    messages: [{ role: "system", content: instructions }, { role: "user", content: observation }],
  });
  return result.choices[0].message.content;
}

// Each request describes the current exercise only. Never replay a plan tail.
export async function nextTrialPlan(state, goal, signal, getCredential) {
  const { route, built, charged } = state;
  const observation = JSON.stringify({ goal, route, built, charged, ...inventory(state) });
  const text = getCredential
    ? await byokDecision(observation, signal, getCredential)
    : await deviceDecision(observation, signal);
  signal.throwIfAborted();
  return validatePlan(state, text);
}
