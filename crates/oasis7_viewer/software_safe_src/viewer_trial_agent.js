import { advanceTrial, inventory } from "./viewer_first_iron_trial.js";

function validatePlan(state, plan) {
  if (!Array.isArray(plan) || !plan.length || plan.length > 4) throw Error("invalid_plan");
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

async function deviceDecision(snapshot, signal) {
  const api = globalThis.LanguageModel;
  const options = { expectedOutputs: [{ type: "text", languages: ["en"] }] };
  if (!api || await api.availability(options) !== "available" || signal.aborted) throw Error("device");
  const session = await api.create({ ...options, signal });
  try {
    signal.throwIfAborted();
    const text = await session.prompt(
      'Plan remaining actions for R7. Reply only with JSON like {"plan":["near","build","smelt"]}. ' +
      "Respect the goal. Mine once: near costs 2 power for 4 ore, far costs 6 for 8. " +
      "Build once before or after mining. Charge restores 2 only below 8. Smelt with furnace, 4 ore and 8 power. " +
      "Use stop for impossible or completed goals. Allowed actions: near far build charge smelt stop. " +
      JSON.stringify(snapshot), { signal });
    return JSON.parse(text);
  } finally { session.destroy(); }
}

async function officialDecision(snapshot, signal, onBudget) {
  const response = await fetch("/api/public/first-iron/decision", {
    method: "POST", credentials: "omit", redirect: "error", cache: "no-store", referrerPolicy: "no-referrer",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ request_id: crypto.randomUUID(), ...snapshot }), signal,
  });
  const reply = await response.json();
  if (!signal.aborted && Number.isInteger(reply.remaining) && reply.remaining >= 0 && reply.remaining <= 12) {
    onBudget(reply.remaining);
  }
  if (response.status === 429) throw Error("quota");
  if (!response.ok) throw Error("unavailable");
  return reply;
}

// A new observation and a new decision for every action. Never replay a plan tail.
export async function nextTrialPlan(state, goal, device, signal, onBudget) {
  const { route, built, charged } = state;
  const snapshot = { goal, route, built, charged };
  const reply = device
    ? await deviceDecision({ ...snapshot, ...inventory(state) }, signal)
    : await officialDecision(snapshot, signal, onBudget);
  signal.throwIfAborted();
  return validatePlan(state, reply.plan);
}
