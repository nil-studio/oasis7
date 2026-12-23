export function browserAgentLockName(world, accountId, agentId) {
  return 'oasis7:browser-agent:' + JSON.stringify([world.world_id, world.genesis_digest, accountId, agentId]);
}

export class LegacyRunGuardError extends Error {
  constructor(code) { super(code); this.name = "LegacyRunGuardError"; this.code = code; }
}

// The Launcher returns exactly this negative capability. A missing route or
// an empty list for one session cannot prove that all workers are disabled.
const proofFields = ["ok", "enabled", "authenticated", "executor_available", "reason", "presets"];
function disabled(cap) {
  return cap?.ok === true && Object.keys(cap).length === proofFields.length
    && proofFields.every(key => Object.hasOwn(cap, key))
    && cap.enabled === false && cap.authenticated === false
    && cap.executor_available === false && cap.reason === "deployment_unavailable"
    && Array.isArray(cap.presets) && cap.presets.length === 0;
}

export async function assertNoLegacyRun({ fetch: fetchImpl = globalThis.fetch, signal } = {}) {
  let cap;
  try {
    signal?.throwIfAborted();
    const response = await fetchImpl("/v1/agent-client/capabilities", {
      method: "GET", signal, credentials: "same-origin", mode: "same-origin",
      cache: "no-store", redirect: "error", referrerPolicy: "no-referrer",
      headers: { Accept: "application/json" },
    });
    if (response.status === 200 && response.ok) cap = await response.json();
    signal?.throwIfAborted();
  } catch {
    throw new LegacyRunGuardError("legacy_state_unknown");
  }
  if (disabled(cap)) return;
  if (cap?.ok === true && cap.enabled === true) {
    throw new LegacyRunGuardError("legacy_migration_required");
  }
  throw new LegacyRunGuardError("legacy_state_unknown");
}
